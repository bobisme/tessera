//! The stack for functions that call themselves, from the runtime that programs
//! link, called as generated code does.
use super::*;

const MAIN: &str = r#"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
typedef uint32_t (*callee)(const uint64_t *, uint64_t *, uint64_t *);
extern uint32_t nc_recursion_ready_v1(const uint64_t *, uint64_t *, uint64_t *);
extern uint32_t nc_recursion_room_v1(const uint64_t *, uint64_t *, uint64_t *);
extern uint32_t nc_recursion_enter_v1(callee, const uint64_t *, uint64_t *, uint64_t *);
#define HERE ((uintptr_t)__builtin_frame_address(0))
#define MIB ((uintptr_t)1 << 20)
static uintptr_t outer, top;

static int full(void) {
    uint64_t out;
    assert(nc_recursion_room_v1(0, &out, 0) == 0);
    return out != 0;
}
static uint32_t inner(const uint64_t *args, uint64_t *out, uint64_t *failure) {
    /* Below its caller on the same stack, not at the top again. */
    assert(HERE < outer && outer - HERE < MIB);
    *out = args[0] + 1;
    failure[0] = 7;
    return 3;
}
static uint32_t helper(const uint64_t *args, uint64_t *out, uint64_t *failure) {
    return nc_recursion_enter_v1(inner, args, out, failure);
}
static uint32_t again(const uint64_t *args, uint64_t *out, uint64_t *failure) {
    volatile char used[4096];
    used[0] = 1;
    outer = HERE;
    uint32_t status = helper(args, out, failure);
    assert(used[0] == 1 && !full());
    return status;
}
__attribute__((noinline)) static uint64_t last(void) {
    /* What is left is for the runtime: nearly 8 MiB, down to the last page. */
    volatile char rest[7 << 20];
    memset((void *)rest, 1, sizeof rest);
    uintptr_t used = top - HERE;
    assert(used > 240 * MIB && used < 256 * MIB);
    return rest[5];
}
static uint64_t down(void) {
    volatile char frame[65536];
    frame[0] = 1;
    return (full() ? last() : down()) + frame[0];
}
static uint32_t deep(const uint64_t *args, uint64_t *out, uint64_t *failure) {
    top = HERE;
    *out = down();
    return 0;
}
static uint64_t endless(uint64_t n) {
    volatile char frame[2048];
    frame[0] = (char)n;
    return endless(n + 1) + frame[0];
}
static uint32_t overflow(const uint64_t *args, uint64_t *out, uint64_t *failure) {
    *out = endless(0);
    return 0;
}
/* 1 MiB without access right below 255 MiB. Other memory could lie below. */
static int guarded(void) {
    FILE *maps = fopen("/proc/self/maps", "r");
    char line[512], access[8];
    unsigned long from, to, end = 0;
    int found = 0;
    while (fgets(line, sizeof line, maps)) {
        if (sscanf(line, "%lx-%lx %7s", &from, &to, access) != 3) continue;
        if (end == from && to - from == 255 * MIB && !strcmp(access, "rw-p")) found = 1;
        end = to - from == MIB && !strcmp(access, "---p") ? to : 0;
    }
    fclose(maps);
    return found;
}
int main(int argc, char **argv) {
    uint64_t args[1] = {41}, out = 0, failure[4] = {0}, refused = 9;
    struct rlimit no_core = {0, 0};
    setrlimit(RLIMIT_CORE, &no_core);
    if (argc > 2) {
        struct rlimit little = {100 * MIB, 100 * MIB};
        setrlimit(RLIMIT_AS, &little);
        assert(nc_recursion_ready_v1(0, &refused, 0) == 0 && refused == 1);
        return 0;
    }
    if (argc > 1 && !strcmp(argv[1], "unready")) nc_recursion_enter_v1(deep, args, &out, failure);
    assert(nc_recursion_ready_v1(0, &refused, 0) == 0 && refused == 0);
    assert(nc_recursion_ready_v1(0, &refused, 0) == 0 && refused == 0);
    assert(guarded());
    if (argc > 1) nc_recursion_enter_v1(overflow, args, &out, failure);
    for (int i = 0; i < 3; i++) {
        /* The status, the result and the failure of the innermost one. */
        assert(nc_recursion_enter_v1(again, args, &out, failure) == 3);
        assert(out == 42 && failure[0] == 7);
        assert(nc_recursion_enter_v1(deep, args, &out, failure) == 0 && out > 3000);
    }
    puts("done");
    return 0;
}
"#;

#[test]
fn a_nested_entry_stays_and_the_ends_of_the_stack_hold() {
    use std::os::unix::process::ExitStatusExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu");
    let (mut command, archive) = launcher_build::archive(
        &runtime,
        &launcher_build::shared().join("accounting"),
        None,
        &[],
    );
    command.args(["--cfg", "tessera_launcher_test_allocations", "-Dwarnings"]);
    checked(&mut command);
    let object = root.join("recursion.o");
    let wanted = ["ready", "room", "enter"].map(|name| format!("-Wl,-u,nc_recursion_{name}_v1"));
    checked(
        Command::new("cc")
            .args(["-r", "-Wl,--gc-sections"])
            .args(wanted)
            .arg("-o")
            .arg(&object)
            .arg(&archive),
    );
    let (source, program) = (root.join("main.c"), root.join("main"));
    fs::write(&source, MAIN).unwrap();
    checked(
        Command::new("cc")
            .args([
                "-O1",
                "-fno-optimize-sibling-calls",
                "-fstack-clash-protection",
            ])
            .args([&source, &object])
            .arg("-lm")
            .arg("-o")
            .arg(&program),
    );
    let run = |args: &[&str]| Command::new(&program).args(args).output().unwrap();
    let good = run(&[]);
    assert!(
        good.status.success() && good.stdout == b"done\n",
        "{good:?}"
    );
    assert!(run(&["little", "space"]).status.success());
    // An overflow reaches the guard, and nothing enters a stack that is not there.
    assert_eq!(run(&["overflow"]).status.signal(), Some(11));
    assert_eq!(run(&["unready"]).status.signal(), Some(6));
}
