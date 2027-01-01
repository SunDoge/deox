// Isolated LLVM 23 worker. Input records are length + IR + NUL, output
// records are length + native object, both in request order with native u64 lengths.
#include <llvm-c/Analysis.h>
#include <llvm-c/Core.h>
#include <llvm-c/IRReader.h>
#include <llvm-c/TargetMachine.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

enum { MAX_UNITS = 4096, MAX_THREADS = 24 };
#ifdef __APPLE__
static const char *triple = DEOX_TRIPLE;
static const char *cpu = "apple-m1";
#else
static const char *triple = "x86_64-unknown-linux-gnu";
static const char *cpu = "x86-64";
#endif
static LLVMTargetRef target;
static struct Job {
    const char *ir;
    size_t size;
    LLVMMemoryBufferRef object;
} jobs[MAX_UNITS];
static size_t count;
static atomic_size_t next;
static atomic_bool failed;

static void fail(char *error) {
    if (!atomic_exchange(&failed, 1))
        fprintf(stderr, "LLVM debug codegen: %s\n", error ? error : "target unavailable");
    if (error) LLVMDisposeMessage(error);
}

// Keep all mutable LLVM state private to a thread. Contexts are per unit:
// named structs in different units may use the same identifier.
static void *compile(void *unused) {
    (void)unused;
    LLVMTargetMachineRef machine = LLVMCreateTargetMachine(
        target, triple, cpu, "", LLVMCodeGenLevelNone,
        LLVMRelocPIC, LLVMCodeModelDefault);
    if (!machine) {
        fail(NULL);
        return NULL;
    }
    LLVMTargetDataRef layout = LLVMCreateTargetDataLayout(machine);
    while (!atomic_load(&failed)) {
        size_t i = atomic_fetch_add(&next, 1);
        if (i >= count) break;
        struct Job *job = &jobs[i];
        LLVMContextRef context = LLVMContextCreate();
        LLVMMemoryBufferRef input = LLVMCreateMemoryBufferWithMemoryRange(
            job->ir, job->size, "deox", 1);
        LLVMModuleRef module = NULL;
        char *error = NULL;
        if (LLVMParseIRInContext2(context, input, &module, &error)) {
            fail(error);
        } else {
            LLVMSetTarget(module, triple);
            LLVMSetModuleDataLayout(module, layout);
            if (LLVMVerifyModule(module, LLVMReturnStatusAction, &error)) {
                fail(error);
            } else {
                LLVMDisposeMessage(error);
                error = NULL;
                if (LLVMTargetMachineEmitToMemoryBuffer(machine, module,
                        LLVMObjectFile, &error, &job->object))
                    fail(error);
            }
            LLVMDisposeModule(module);
        }
        LLVMDisposeMemoryBuffer(input);
        LLVMContextDispose(context);
    }
    LLVMDisposeTargetData(layout);
    LLVMDisposeTargetMachine(machine);
    return NULL;
}

static int read_jobs(LLVMMemoryBufferRef input) {
    const char *p = LLVMGetBufferStart(input);
    size_t len = LLVMGetBufferSize(input);
    while (len) {
        if (count == MAX_UNITS || len < sizeof(uint64_t)) return 0;
        uint64_t n;
        memcpy(&n, p, sizeof(n));
        p += sizeof(n);
        len -= sizeof(n);
        if (n >= len || p[n] != 0) return 0;
        jobs[count++] = (struct Job){p, n, NULL};
        len -= n + 1;
        p += n + 1;
    }
    return count != 0;
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    LLVMMemoryBufferRef input;
    char *error = NULL;
    if (LLVMCreateMemoryBufferWithContentsOfFile(argv[1], &input, &error)) {
        fail(error);
        return 1;
    }
    if (!read_jobs(input)) {
        fprintf(stderr, "invalid LLVM debug batch\n");
        LLVMDisposeMemoryBuffer(input);
        return 2;
    }
    if (LLVMInitializeNativeTarget() || LLVMInitializeNativeAsmPrinter()) return 1;
    if (LLVMGetTargetFromTriple(triple, &target, &error)) {
        fail(error);
        return 1;
    }

    // Don't start extra threads for small edits. If a thread can't be
    // created, the remaining threads (including main) drain the same queue.
    pthread_t threads[MAX_THREADS - 1];
    size_t started = 0;
    long cpus = sysconf(_SC_NPROCESSORS_ONLN);
    size_t limit = cpus > 0 && cpus < MAX_THREADS ? (size_t)cpus : MAX_THREADS;
    size_t jobs_per_thread = LLVMGetBufferSize(input) >= 4 * 1024 * 1024 ? 1 : 3;
    while (started + 1 < limit && (started + 1) * jobs_per_thread < count) {
        if (pthread_create(&threads[started], NULL, compile, NULL)) break;
        ++started;
    }
    compile(NULL);
    for (size_t i = 0; i < started; ++i) pthread_join(threads[i], NULL);
    LLVMDisposeMemoryBuffer(input);

    int ok = !atomic_load(&failed);
    for (size_t i = 0; i < count; ++i) {
        LLVMMemoryBufferRef obj = jobs[i].object;
        if (ok) {
            uint64_t n = LLVMGetBufferSize(obj);
            ok = fwrite(&n, sizeof(n), 1, stdout) == 1 &&
                 fwrite(LLVMGetBufferStart(obj), 1, n, stdout) == n;
        }
        if (obj) LLVMDisposeMemoryBuffer(obj);
    }
    return ok && !fflush(stdout) ? 0 : 1;
}
