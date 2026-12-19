// Optional handwritten CUDA baseline using CUB's block reduction primitive.
#include <cub/block/block_reduce.cuh>
#include <algorithm>
#include <cassert>
#include <cstdio>
#include <vector>

template<bool square>
__global__ void reduce(const float *x, float *out, int n) {
    using Block = cub::BlockReduce<float,256>;
    __shared__ typename Block::TempStorage scratch;
    int i = blockIdx.x*256 + threadIdx.x;
    float v = i < n ? x[i] : 0;
    float s = Block(scratch).Sum(square ? v*v : v);
    if (!threadIdx.x) out[blockIdx.x] = s;
}
int main(){
    cudaEvent_t start,stop;
    cudaEventCreate(&start);
    cudaEventCreate(&stop);
    puts("n\tcuda_cub_us");
    for (int n : {256,4096,16384,65536,262144,1048576,4194304}) {
        std::vector<float> input(n,1);
        for (int i=1;i<n;i+=2) input[i]=-1;
        float *x,*a,*b;
        cudaMalloc(&x,4*n);
        cudaMalloc(&a,4*(n/256));
        cudaMalloc(&b,4*(n/256));
        cudaMemcpy(x,input.data(),4*n,cudaMemcpyHostToDevice);
        float times[9];
        for(int trial=-1;trial<9;trial++){
            cudaEventRecord(start);
            int count=n/256;
            reduce<true><<<count,256>>>(x,a,n);
            while(count>1){
                reduce<false><<<(count+255)/256,256>>>(a,b,count);
                count=(count+255)/256;
                std::swap(a,b);
            }
            cudaEventRecord(stop);
            cudaEventSynchronize(stop);
            float result=0;
            cudaMemcpy(&result,a,4,cudaMemcpyDeviceToHost);
            assert(result==n);
            if(trial>=0) cudaEventElapsedTime(&times[trial],start,stop);
        }
        std::sort(times,times+9);
        printf("%d\t%.3f\n",n,times[4]*1000);
        cudaFree(x);cudaFree(a);cudaFree(b);
    }
}
