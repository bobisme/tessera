/* Driver ABI fixture: no GPU work, only enough state to check observation. */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

static unsigned char token;
static int completed;

int cuInit(unsigned flags) { return 0; }
int cuDeviceGet(int *device, int index) { *device = index; return 0; }
int cuDeviceGetName(char *name, int size, int device) {
    strcpy(name, "observation fixture");
    return 0;
}
int cuCtxCreate_v2(void **context, unsigned flags, int device) { *context = &token; return 0; }
int cuCtxDestroy_v2(void *context) { return 0; }
int cuModuleLoadData(void **module, const void *ptx) { *module = &token; return 0; }
int cuModuleGetFunction(void **fn, void *module, const char *name) { *fn = &token; return 0; }
int cuMemAlloc_v2(uint64_t *address, size_t bytes) {
    *address = (uintptr_t)calloc(1, bytes);
    return *address ? 0 : 2;
}
int cuMemcpyHtoD_v2(uint64_t dst, const void *src, size_t n) {
    memcpy((void *)(uintptr_t)dst, src, n);
    return 0;
}
int cuMemcpyDtoD_v2(uint64_t dst, uint64_t src, size_t n) {
    return cuMemcpyHtoD_v2(dst, (const void *)(uintptr_t)src, n);
}
int cuMemcpyDtoH_v2(void *dst, uint64_t src, size_t n) {
    memcpy(dst, (const void *)(uintptr_t)src, n);
    completed = 1;
    return 0;
}
int cuMemsetD32_v2(uint64_t address, unsigned value, size_t n) {
    unsigned *words = (unsigned *)(uintptr_t)address;
    for (size_t i = 0; i < n; ++i) words[i] = value;
    return 0;
}
int cuLaunchKernel(void *kernel, unsigned gx, unsigned gy, unsigned gz,
                   unsigned bx, unsigned by, unsigned bz, unsigned shared,
                   void *stream, void **params, void **extra) {
    return 0;
}
int cuEventCreate(void **event, unsigned flags) { *event = &token; return 0; }
int cuEventRecord(void *event, void *stream) { completed = 0; return 0; }
int cuEventSynchronize(void *event) { abort(); }
int cuEventElapsedTime(float *ms, void *begin, void *end) {
    if (!completed) abort();
    *ms = 0.02f;
    return 0;
}
int cuEventDestroy_v2(void *event) { return 0; }
int cuStreamCreate(void **stream, unsigned flags) { *stream = &token; return 0; }
int cuStreamDestroy_v2(void *stream) { return 0; }
int cuStreamBeginCapture_v2(void *stream, int mode) {
    return getenv("FIXTURE_CAPTURE_FAIL") ? 900 : 0;
}
int cuStreamEndCapture(void *stream, void **graph) { *graph = &token; return 0; }
int cuGraphInstantiateWithFlags(void **exec, void *graph, uint64_t flags) { *exec = &token; return 0; }
int cuGraphLaunch(void *exec, void *stream) { return 0; }
int cuGraphDestroy(void *graph) { return 0; }
int cuGraphExecDestroy(void *exec) { return 0; }
