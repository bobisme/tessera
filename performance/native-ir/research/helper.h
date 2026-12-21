#include <stdlib.h>
#include <stdint.h>
// Count scalar starts in valid UTF-8 or translate bytes, with an ordered
// sentinel failure. Return relative offset on failure.
#ifdef SERVICE
int consume(const unsigned char *, size_t, int, uint64_t *, size_t *);
#else
#ifdef INLINE
static inline __attribute__((always_inline))
#endif
int consume(const unsigned char *x,size_t n,int kind,uint64_t *sum,size_t *bad) {
    uint64_t partial=0;
    if (kind==0) {
        for(size_t i=0;i<n;i++)
#ifdef DIRECT_UPDATE
            *sum+=(x[i]&192)!=128;
#else
            partial+=(x[i]&192)!=128;
#endif
    } else if (kind==1) {
        for(size_t i=0;i<n;i++)
#ifdef DIRECT_UPDATE
            *sum+=2*(x[i]+3);
#else
            partial+=2*(x[i]+3);
#endif
    } else {
        uint16_t *buffer=malloc(n*sizeof(*buffer));
        if (!buffer) return 2;
        for(size_t i=0;i<n;i++) {
            if(x[i]==255){*bad=i;free(buffer);return 1;}
            buffer[i]=2*(x[i]+3);
        }
        for(size_t i=0;i<n;i++)
#ifdef DIRECT_UPDATE
            *sum+=buffer[i];
#else
            partial+=buffer[i];
#endif
        free(buffer);
    }
    *sum+=partial;
    return 0;
}
#endif
