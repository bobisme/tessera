#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
static uint64_t now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC,&t);
    return t.tv_sec*1000000000UL+t.tv_nsec;
}
int main(int argc,char **argv) {
    if(argc!=2)return 2;
    size_t cells=strtoul(argv[1],NULL,10);
    uint64_t start=now(),n=0;
    do {
        for(int i=0;i<64;i++){
            void *p=calloc(cells+1,8);
            if(!p)return 2;
            __asm__ volatile("" :: "r"(p) : "memory");
            free(p);
        }
        n+=64;
    }while(now()-start<5000000);
    printf("%.3f\n",(double)(now()-start)/n);
}
