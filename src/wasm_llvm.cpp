// Single-use worker for the pinned LLVM and LLD libraries. The Rust driver
// owns all cache decisions, input paths, and publication of the result.
#include <llvm-c/Core.h>
#include <llvm-c/Analysis.h>
#include <llvm-c/IRReader.h>
#include <llvm-c/TargetMachine.h>
#include <llvm-c/Transforms/PassBuilder.h>
#include <llvm/Support/raw_ostream.h>
#include <lld/Common/Driver.h>
#include <cstdio>
#include <cstring>


LLD_HAS_DRIVER(wasm)

static bool emit(const char *level, const char *input, const char *output) {
    LLVMInitializeWebAssemblyTargetInfo();
    LLVMInitializeWebAssemblyTarget();
    LLVMInitializeWebAssemblyTargetMC();
    LLVMInitializeWebAssemblyAsmPrinter();
    LLVMInitializeWebAssemblyAsmParser();
    LLVMContextRef context = LLVMContextCreate();
    LLVMMemoryBufferRef buffer;
    LLVMModuleRef module;
    char *error = nullptr;
    auto failed = [&]() {
        fprintf(stderr, "LLVM wasm: %s\n", error ? error : "target unavailable");
        return false;
    };
    if (LLVMCreateMemoryBufferWithContentsOfFile(input, &buffer, &error) ||
        LLVMParseIRInContext2(context, buffer, &module, &error)) return failed();
    LLVMDisposeMemoryBuffer(buffer);
    LLVMTargetRef target;
    const char *triple = LLVMGetTarget(module);
    if (LLVMGetTargetFromTriple(triple, &target, &error)) return failed();
    bool debug = !strcmp(level, "-O0");
    auto machine = LLVMCreateTargetMachine(target, triple, "generic", "",
        debug ? LLVMCodeGenLevelNone : LLVMCodeGenLevelDefault,
        LLVMRelocStatic, LLVMCodeModelDefault);
    if (!machine) return failed();
    auto layout = LLVMCreateTargetDataLayout(machine);
    LLVMSetModuleDataLayout(module, layout);
    if (LLVMVerifyModule(module, LLVMReturnStatusAction, &error)) return failed();
    LLVMDisposeMessage(error);
    error = nullptr;
    // LLVM 23 represents size preferences as function attributes.
    if (level[2] == 's' || level[2] == 'z') {
        auto mark = [&](const char *name) {
            auto id = LLVMGetEnumAttributeKindForName(name, strlen(name));
            auto attr = LLVMCreateEnumAttribute(context, id, 0);
            for (auto f = LLVMGetFirstFunction(module); f; f = LLVMGetNextFunction(f))
                if (!LLVMIsDeclaration(f))
                    LLVMAddAttributeAtIndex(f, LLVMAttributeFunctionIndex, attr);
        };
        mark("optsize");
        if (level[2] == 'z') mark("minsize");
    }
    // At -O0 every remaining stack slot becomes Wasm linear-memory traffic.
    // Promote non-escaping locals before both codegen and the host's JIT.
    auto opts = LLVMCreatePassBuilderOptions();
    const char *passes = debug ? "function(mem2reg,simplifycfg)" : "default<O2>";
    auto pass_error = LLVMRunPasses(module, passes, machine, opts);
    LLVMDisposePassBuilderOptions(opts);
    if (pass_error) {
        char *message = LLVMGetErrorMessage(pass_error);
        fprintf(stderr, "LLVM wasm passes: %s\n", message);
        LLVMDisposeErrorMessage(message);
        return false;
    }
    if (LLVMTargetMachineEmitToFile(machine, module, output, LLVMObjectFile, &error))
        return failed();
    LLVMDisposeTargetData(layout);
    LLVMDisposeTargetMachine(machine);
    LLVMDisposeModule(module);
    LLVMContextDispose(context);
    return true;
}

int main(int argc, const char **argv) {
    // [level input.ll output.o] [wasm-ld ...]
    if (argc < 2) return 2;
    if (strcmp(argv[1], "wasm-ld")) {
        if (argc < 4 || !emit(argv[1], argv[2], argv[3])) return 1;
        argc -= 3;
        argv += 3;
    }
    if (argc == 1) return 0;
    return lld::wasm::link({argv + 1, size_t(argc - 1)}, llvm::outs(),
                           llvm::errs(), true, false) ? 0 : 1;
}
