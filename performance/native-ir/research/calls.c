#include "helper.h"
#include <stdio.h>
#include <time.h>
static uint64_t now(void){
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC,&t);
    return t.tv_sec*1000000000UL+t.tv_nsec;
}
static uint64_t run(unsigned char *x,size_t n,int kind) {
    uint64_t sum=0;
    for(size_t start=0;start<n;){
        size_t len=CHUNK ? CHUNK : n;
        if(len>n-start)len=n-start;
        size_t bad=0;
        int rc=consume(x+start,len,kind,&sum,&bad);
        if(rc==2)abort();
        if(rc)return UINT64_MAX-(start+bad);
        start+=len;
    }
    return sum;
}
int main(int argc,char **argv){
    if(argc==1)return 0;
    int kind=atoi(argv[1]);
    size_t n=65536;
    unsigned char *x=malloc(n);
    if(!x)return 2;
    uint64_t expected=0;
    for(size_t i=0;i<n;i++){
        x[i]=i%2?0xbb:0xce;
        expected+=kind?2*(x[i]+3):!(i%2);
    }
    if(kind>2){
        size_t bad=kind==3?0:n-2;
        x[bad]=255;
        expected=UINT64_MAX-bad;
    }
    if(run(x,n,kind)!=expected)abort();
    uint64_t start=now(),count=0;
    do{
        for(int i=0;i<8;i++){
            __asm__ volatile("" ::: "memory");
            if(run(x,n,kind)!=expected)abort();
        }
        count+=8;
    }while(now()-start<5000000);
    printf("%.3f\n",(double)(now()-start)/count);
    free(x);
}
