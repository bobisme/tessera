// tessera-llvm: compile one textual LLVM IR module to one x86-64 object.
//
//   tessera-llvm (-O0 | -O3) [--verify-each] [--max-cpu-seconds N] IN.ll OUT.o
//   tessera-llvm --version
//
// Built by build.py and shipped in the native runtime package, which runs it for
// `tessera build --backend llvm`. Settings follow what `clang -target
// x86_64-pc-linux-gnu -O3 -x ir -c` passes to LLVM, so both give the same
// object. Exit status: 0 success, 1 the module was refused or LLVM reported an
// error, 2 usage, 3 the CPU limit was reached. A crash is a signal. The object
// is written only after code generation succeeds, under a temporary name in the
// destination directory, and then renamed.
#include "llvm/Analysis/CGSCCPassManager.h"
#include "llvm/Analysis/LoopAnalysisManager.h"
#include "llvm/Analysis/RuntimeLibcallInfo.h"
#include "llvm/Analysis/TargetLibraryInfo.h"
#include "llvm/Analysis/TargetTransformInfo.h"
#include "llvm/AsmParser/Parser.h"
#include "llvm/Config/llvm-config.h"
#include "llvm/IR/DiagnosticInfo.h"
#include "llvm/IR/DiagnosticPrinter.h"
#include "llvm/IR/LLVMContext.h"
#include "llvm/IR/LegacyPassManager.h"
#include "llvm/IR/Module.h"
#include "llvm/IR/PassManager.h"
#include "llvm/IR/Verifier.h"
#include "llvm/MC/TargetRegistry.h"
#include "llvm/Passes/PassBuilder.h"
#include "llvm/Passes/StandardInstrumentations.h"
#include "llvm/Support/SourceMgr.h"
#include "llvm/Support/raw_ostream.h"
#include "llvm/Target/TargetMachine.h"
#include "llvm/Target/TargetOptions.h"

#include <algorithm>
#include <cerrno>
#include <csignal>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <string>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <unistd.h>

using namespace llvm;

// Only the x86 back end is linked in.
extern "C" {
void LLVMInitializeX86TargetInfo();
void LLVMInitializeX86Target();
void LLVMInitializeX86TargetMC();
void LLVMInitializeX86AsmPrinter();
void LLVMInitializeX86AsmParser();
}

static constexpr const char *TargetName = "x86_64-pc-linux-gnu";

[[noreturn]] static void fail(const Twine &message, int status = 1) {
  errs() << "tessera-llvm: " << message << "\n";
  errs().flush();
  _exit(status);
}

static void outOfTime(int) {
  static const char text[] = "tessera-llvm: reached the CPU time limit\n";
  (void)!write(2, text, sizeof text - 1);
  _exit(3);
}

// Remarks are ignored; anything LLVM calls an error ends the build.
struct Diagnostics : DiagnosticHandler {
  bool handleDiagnostics(const DiagnosticInfo &info) override {
    if (info.getSeverity() != DS_Error)
      return true;
    std::string text;
    raw_string_ostream stream(text);
    DiagnosticPrinterRawOStream printer(stream);
    info.print(printer);
    fail(text);
  }
};

static void writeObject(const std::string &path, StringRef bytes) {
  std::string temporary = path + ".XXXXXX";
  int file = mkostemp(temporary.data(), O_CLOEXEC);
  if (file < 0)
    fail("create " + temporary + ": " + strerror(errno));
  auto stop = [&](const char *what) {
    int error = errno;
    unlink(temporary.c_str());
    fail(Twine(what) + " " + path + ": " + strerror(error));
  };
  while (!bytes.empty()) {
    ssize_t count = write(file, bytes.data(), bytes.size());
    if (count < 0 && errno == EINTR)
      continue;
    if (count < 0)
      stop("write");
    bytes = bytes.drop_front(count);
  }
  if (fchmod(file, 0644) != 0 || close(file) != 0)
    stop("write");
  if (rename(temporary.c_str(), path.c_str()) != 0)
    stop("publish");
}

int main(int argc, char **argv) {
  // Do not outlive the compiler that started this process.
  prctl(PR_SET_PDEATHSIG, SIGKILL);
  // Make a file size limit a write error, so the temporary file is removed.
  signal(SIGXFSZ, SIG_IGN);
  if (argc == 2 && StringRef(argv[1]) == "--version") {
    outs() << "tessera-llvm 1 (LLVM " LLVM_VERSION_STRING ", " << TargetName
           << ")\n";
    return 0;
  }
  int level = -1;
  bool verifyEach = false;
  std::string paths[2];
  int count = 0;
  for (int i = 1; i < argc; i++) {
    StringRef arg = argv[i];
    if (arg == "-O0" || arg == "-O3")
      level = arg.back() - '0';
    else if (arg == "--verify-each")
      verifyEach = true;
    else if (arg == "--max-cpu-seconds" && i + 1 < argc) {
      unsigned seconds;
      if (StringRef(argv[++i]).getAsInteger(10, seconds) || seconds == 0)
        fail("invalid --max-cpu-seconds", 2);
      signal(SIGXCPU, outOfTime);
      rlimit limit;
      if (getrlimit(RLIMIT_CPU, &limit) != 0)
        fail(Twine("read the CPU limit: ") + strerror(errno));
      // Keep a lower limit that is already set. The hard limit stays, and the
      // handler ends the process at the soft one.
      limit.rlim_cur = std::min<rlim_t>(limit.rlim_cur, seconds);
      if (setrlimit(RLIMIT_CPU, &limit) != 0)
        fail(Twine("set the CPU limit: ") + strerror(errno));
    } else if (arg.starts_with("-") || count == 2)
      fail("unexpected argument " + arg, 2);
    else
      paths[count++] = arg.str();
  }
  if (level < 0 || count != 2)
    fail("usage: tessera-llvm (-O0|-O3) [--verify-each] "
         "[--max-cpu-seconds N] IN.ll OUT.o",
         2);

  LLVMInitializeX86TargetInfo();
  LLVMInitializeX86Target();
  LLVMInitializeX86TargetMC();
  LLVMInitializeX86AsmPrinter();
  // Without this, inline assembly aborts instead of reporting an error.
  LLVMInitializeX86AsmParser();

  LLVMContext context;
  context.setDefaultTargetCPU("x86-64");
  context.setDiagnosticHandler(std::make_unique<Diagnostics>());
  SMDiagnostic error;
  std::unique_ptr<Module> module = parseAssemblyFile(paths[0], error, context);
  if (!module) {
    error.print("tessera-llvm", errs(), /*ShowColors=*/false);
    return 1;
  }
  // Textual IR needs its names to parse; new values need none.
  context.setDiscardValueNames(true);

  Triple triple(TargetName);
  if (module->getTargetTriple() != triple)
    fail("the module is for target '" + module->getTargetTriple().str() +
         "', not " + TargetName);
  std::string message;
  const Target *target = TargetRegistry::lookupTarget(triple, message);
  if (!target)
    fail(message);

  // The defaults of clang's cc1 for this target; see initTargetOptions in
  // clang/lib/CodeGen/BackendUtil.cpp.
  TargetOptions options;
  options.AllowFPOpFusion = FPOpFusion::Standard;
  options.UseInitArray = true;
  options.EmitAddrsig = true;
  options.UniqueSectionNames = true;
  options.DebuggerTuning = DebuggerKind::GDB;
  options.MCOptions.X86RelaxRelocations = true;
  std::unique_ptr<TargetMachine> machine(target->createTargetMachine(
      triple, "x86-64", "", options, Reloc::PIC_, std::nullopt,
      level == 0 ? CodeGenOptLevel::None : CodeGenOptLevel::Aggressive));
  if (!machine)
    fail("no target machine");
  if (module->getDataLayout() != machine->createDataLayout())
    fail("the module has data layout '" +
         module->getDataLayout().getStringRepresentation() +
         "', and LLVM expects '" +
         machine->createDataLayout().getStringRepresentation() + "'");

  std::string broken;
  raw_string_ostream brokenStream(broken);
  if (verifyModule(*module, &brokenStream))
    fail("the module is invalid: " + StringRef(broken).rtrim());

  TargetLibraryInfoImpl libraries(triple);
  {
    PipelineTuningOptions tuning;
    tuning.LoopUnrolling = tuning.LoopInterleaving = level == 3;
    tuning.LoopVectorization = tuning.SLPVectorization = level == 3;
    tuning.CallGraphProfile = true;
    LoopAnalysisManager loops;
    FunctionAnalysisManager functions;
    CGSCCAnalysisManager components;
    ModuleAnalysisManager modules;
    PassInstrumentationCallbacks callbacks;
    StandardInstrumentations standard(context, /*DebugLogging=*/false,
                                      verifyEach);
    standard.registerCallbacks(callbacks, &modules);
    PassBuilder builder(machine.get(), tuning, std::nullopt, &callbacks);
    functions.registerPass([&] { return TargetLibraryAnalysis(libraries); });
    builder.registerModuleAnalyses(modules);
    builder.registerCGSCCAnalyses(components);
    builder.registerFunctionAnalyses(functions);
    builder.registerLoopAnalyses(loops);
    builder.crossRegisterProxies(loops, functions, components, modules);
    ModulePassManager passes = builder.buildPerModuleDefaultPipeline(
        level == 0 ? OptimizationLevel::O0 : OptimizationLevel::O3);
    passes.run(*module, modules);
  }

  SmallVector<char, 0> object;
  raw_svector_ostream stream(object);
  legacy::PassManager codegen;
  codegen.add(
      createTargetTransformInfoWrapperPass(machine->getTargetIRAnalysis()));
  codegen.add(new TargetLibraryInfoWrapperPass(libraries));
  codegen.add(new RuntimeLibraryInfoWrapper(
      triple, options.ExceptionModel, options.FloatABIType, options.EABIVersion,
      options.MCOptions.ABIName, options.VecLib));
  if (machine->addPassesToEmitFile(codegen, stream, nullptr,
                                   CodeGenFileType::ObjectFile,
                                   /*DisableVerify=*/!verifyEach))
    fail("LLVM cannot write an object for this target");
  codegen.run(*module);

  writeObject(paths[1], StringRef(object.data(), object.size()));
  // The process ends here; do not spend time freeing the module.
  outs().flush();
  _exit(0);
}
