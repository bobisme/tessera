// Hand-written comparison kernel. Input already fits i16 and n <= 2^23,
// so even the sum of the largest possible squares fits signed i64.
#include <cuda_runtime.h>
#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstdlib>

using Sum = unsigned long long;
void check(cudaError_t status) {
    if (status != cudaSuccess) {
        std::fprintf(stderr, "%s\n", cudaGetErrorString(status));
        std::exit(1);
    }
}

__global__ void energy(const short* xs, int n, Sum* result) {
    Sum s = 0;
    for (int i = blockIdx.x * blockDim.x + threadIdx.x; i < n; i += gridDim.x * blockDim.x) {
        int x = xs[i];
        s += x * x;
    }
    for (int d = 16; d; d /= 2) s += __shfl_down_sync(0xffffffff, s, d);
    if (threadIdx.x % 32 == 0) atomicAdd(result, s);
}

int main() {
    for (int n : {4096, 1<<20, 1<<23}) {
        short *host, *device;
        Sum *result, expected = 0;
        size_t bytes = n * sizeof(short);
        check(cudaMallocHost(&host, bytes));
        check(cudaMalloc(&device, bytes));
        check(cudaMalloc(&result, sizeof(Sum)));
        for (int i = 0; i < n; ++i) {
            host[i] = (i * 73) % 256 - 127;
            expected += host[i] * host[i];
        }
        check(cudaMemcpy(device, host, bytes, cudaMemcpyHostToDevice));
        for (bool copy : {false, true}) {
            double times[11];
            for (int t = -1; t < 11; ++t) {
                auto start = std::chrono::steady_clock::now();
                for (int r = 0; r < 50; ++r) {
                    if (copy) check(cudaMemcpy(device, host, bytes, cudaMemcpyHostToDevice));
                    check(cudaMemset(result, 0, sizeof(Sum)));
                    energy<<<std::min(1024, n/256),256>>>(device,n,result);
                    check(cudaGetLastError());
                    Sum got;
                    check(cudaMemcpy(&got, result, sizeof(Sum), cudaMemcpyDeviceToHost));
                    if (got != expected) return 1;
                }
                auto elapsed = std::chrono::steady_clock::now() - start;
                if (t >= 0) times[t] = std::chrono::duration<double,std::nano>(elapsed).count()/50/n;
            }
            std::sort(times,times+11);
            std::printf("%d %s median %.4f [%.4f, %.4f] ns/element\n",
                n, copy ? "upload" : "resident",times[5],times[1],times[9]);
        }
        check(cudaFree(result));
        check(cudaFree(device));
        check(cudaFreeHost(host));
    }
}
