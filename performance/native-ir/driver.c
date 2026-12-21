#define _GNU_SOURCE
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <math.h>
#include <time.h>
#ifdef TEXT
#include <json-c/json.h>
#endif

extern const uint64_t meta[];
extern int64_t kernel(uintptr_t, uintptr_t, uintptr_t);

static int64_t runes(uintptr_t address) {
    const uint64_t *words = (const uint64_t *)address;
    const unsigned char *p = (const unsigned char *)words[0];
    int64_t n = 0;
    for (size_t i=0;i<words[1];i++) n += (p[i]&192)!=128;
    return n;
}

static uint64_t ns(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) abort();
    return t.tv_sec*1000000000UL+t.tv_nsec;
}

static void show(uint64_t word) {
    if (meta[1]) {
        double x;
        memcpy(&x,&word,8);
        printf("%.17g",x);
    } else printf("%ld",(long)word);
}

int main(int argc,char **argv) {
    size_t rows=meta[4],cols=meta[5];
    uint64_t *out=calloc(rows*cols+1,8);
    if (!out) return 2;
    char *line=NULL;
    size_t cap=0;
    ssize_t size=getdelim(&line,&cap,0,stdin);
    if (ferror(stdin) || size>INT32_MAX || (size>0 && line[size-1]==0)) return 2;
#ifdef TEXT
    if (size<=0) return 2;
    struct json_tokener *tok=json_tokener_new();
    json_tokener_set_flags(tok,JSON_TOKENER_STRICT|JSON_TOKENER_VALIDATE_UTF8);
    struct json_object *args=json_tokener_parse_ex(tok,line,(int)size);
    if (!json_object_is_type(args,json_type_array) || json_object_array_length(args)!=1) return 2;
    struct json_object *s=json_object_array_get_idx(args,0);
    if (!json_object_is_type(s,json_type_string)) return 2;
    uint64_t data[]={(uintptr_t)json_object_get_string(s),json_object_get_string_len(s)};
#else
    uint64_t *data=calloc(meta[0]+1,8);
    if (!data) return 2;
    char *cursor=size<0 ? "" : line;
    const char *spaces=" \t\n\r\v\f";
    for (size_t i=0;i<meta[0];i++) {
        cursor+=strspn(cursor,spaces);
        if (!*cursor) return 2;
        errno=0;
        char *end;
        if (meta[1]) {
            double x=strtod(cursor,&end);
            if (!isfinite(x)) return 2;
            memcpy(data+i,&x,8);
        } else {
            data[i]=strtoll(cursor,&end,10);
            if (errno) return 2;
        }
        if (end==cursor || (*end && !strchr(spaces,*end))) return 2;
        cursor=end;
    }
    if (cursor[strspn(cursor,spaces)]) return 2;
#endif
    int64_t status=kernel((uintptr_t)data,(uintptr_t)out,(uintptr_t)runes);
    if (status!=INT64_MAX) {
        size_t site=6+2*((uint64_t)status>>32);
        const char *ops[]={"integer","sum","elementwise","matmul product","matmul sum"};
        unsigned op=meta[site+1]+(((unsigned)status)>>31);
        fprintf(stderr,"line %lu: %s overflow at logical index %u\n",meta[site],ops[op],(unsigned)status&0x7fffffff);
        return 1;
    }
    if (argc==2 && !strcmp(argv[1],"--bench")) {
        uint64_t start=ns(),elapsed,count=0;
        do {
            for (int i=0;i<32;i++)
                if (kernel((uintptr_t)data,(uintptr_t)out,(uintptr_t)runes)!=INT64_MAX) abort();
            count+=32;
            elapsed=ns()-start;
        } while (elapsed<30000000);
        fprintf(stderr,"%.3f\n",(double)elapsed/count);
    }
    printf("⟨result: ");
    if (!meta[3]) show(out[0]);
    else {
        printf("[");
        for (size_t i=0;cols && i<rows;i++) {
            if (i) printf(", ");
            if (meta[3]==2) printf("[");
            for (size_t j=0;j<cols;j++){
                if (j) printf(", ");
                show(out[i*cols+j]);
            }
            if (meta[3]==2) printf("]");
        }
        printf("]");
    }
    puts("⟩");
    free(out);
#ifdef TEXT
    json_object_put(args);
    json_tokener_free(tok);
#else
    free(data);
#endif
    free(line);
}
