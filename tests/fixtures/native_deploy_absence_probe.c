#include <stdio.h>
#include <unistd.h>

int main(void) {
    const char *forbidden[] = {
        "/usr/bin/rustc", "/usr/bin/cargo", "/usr/bin/cc", "/usr/bin/clang-23",
        "/compiler/tessera", "/inputs/main.tes", "/runtime-package/cpu-core-v1.o",
        "/runtime-package/launcher-v1.o", "/runtime-package/provider-launcher-v1.o",
        "/runtime-package/task-launcher-v1.o",
        "/runtime-package/launcher-v1.image", "/runtime-package/provider-launcher-v1.image",
        "/runtime-package/task-launcher-v1.image",
        "/usr/local/cuda", "/dev/nvidia0",
        "/home/bob/src", NULL
    };
    for (size_t i=0; forbidden[i]; ++i) {
        if (access(forbidden[i], F_OK) == 0) {
            fprintf(stderr, "unexpected path: %s\n", forbidden[i]);
            return 1;
        }
    }
    puts("runtime isolation paths absent");
    return 0;
}
