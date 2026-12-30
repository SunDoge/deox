// Small isolated LLVM 23 worker. One target machine serves a batch of
// (input IR, output object) pairs. No Clang driver or optimization pipeline.
#include <llvm-c/Analysis.h>
#include <llvm-c/Core.h>
#include <llvm-c/IRReader.h>
#include <llvm-c/TargetMachine.h>
#include <stdio.h>

int main(int argc, char **argv) {
    if (argc < 3 || argc % 2 == 0) return 2;
    LLVMInitializeX86TargetInfo();
    LLVMInitializeX86Target();
    LLVMInitializeX86TargetMC();
    LLVMInitializeX86AsmPrinter();
    const char *triple = "x86_64-unknown-linux-gnu";
    char *error = NULL;
    LLVMTargetRef target;
    if (LLVMGetTargetFromTriple(triple, &target, &error)) goto fail;
    LLVMTargetMachineRef machine = LLVMCreateTargetMachine(
        target, triple, "x86-64", "", LLVMCodeGenLevelNone,
        LLVMRelocPIC, LLVMCodeModelDefault);
    if (!machine) goto fail;
    LLVMTargetDataRef layout = LLVMCreateTargetDataLayout(machine);
    for (int i = 1; i < argc; i += 2) {
        LLVMContextRef context = LLVMContextCreate();
        LLVMMemoryBufferRef buffer;
        LLVMModuleRef module;
        if (LLVMCreateMemoryBufferWithContentsOfFile(argv[i], &buffer, &error) ||
            LLVMParseIRInContext2(context, buffer, &module, &error)) goto fail;
        LLVMDisposeMemoryBuffer(buffer);
        LLVMSetTarget(module, triple);
        LLVMSetModuleDataLayout(module, layout);
        if (LLVMVerifyModule(module, LLVMReturnStatusAction, &error)) goto fail;
        LLVMDisposeMessage(error);
        error = NULL;
        if (LLVMTargetMachineEmitToFile(machine, module, argv[i+1],
                                        LLVMObjectFile, &error)) goto fail;
        LLVMDisposeModule(module);
        LLVMContextDispose(context);
    }
    LLVMDisposeTargetData(layout);
    LLVMDisposeTargetMachine(machine);
    return 0;
fail:
    fprintf(stderr, "LLVM debug codegen: %s\n", error ? error : "target unavailable");
    return 1;
}
