// scan MB HANDLES: the mark phase of a collector that looks for words in the band [MIN, MIN + 2^32) in all writable memory.
#include <immintrin.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1e3 + t.tv_nsec / 1e6; }
int main(int argc, char **argv) {
    size_t words = strtoull(argv[1], 0, 10) * 1000000 / 8, handles = strtoull(argv[2], 0, 10);
    uint64_t *mem = malloc(words * 8), seed = 1;
    for (size_t i = 0; i < words; i++) { seed = seed * 6364136223846793005u + 1442695040888963407u; mem[i] = seed >> 20; }
    uint64_t *bits = calloc(handles / 64 + 1, 8);
    for (size_t i = 0; i < handles; i++) mem[(i * 7919) % words] = 0x8000000000000000u + i;
    for (int round = 0; round < 3; round++) {
        double a = now();
        size_t found = 0;
        // Baseline x86-64: the upper halves of two words at once.
        const __m128i top = _mm_set1_epi32((int)0x80000000);
        for (size_t i = 0; i + 1 < words; i += 2) {
            __m128i v = _mm_loadu_si128((const __m128i *)(mem + i));
            int m = _mm_movemask_ps(_mm_castsi128_ps(_mm_cmpeq_epi32(v, top)));
            if (__builtin_expect(m & 0xa, 0))
                for (int k = 0; k < 2; k++) {
                    uint64_t w = mem[i + k];
                    if (w >> 32 == 0x80000000u && (uint32_t)w < handles) { bits[(uint32_t)w / 64] |= 1ull << (w % 64); found++; }
                }
        }
        double b = now();
        printf("%zu MB with %zu handles: %.2f ms, %.1f GB/s, %zu found\n", words * 8 / 1000000, handles, b - a, words * 8 / 1e6 / (b - a), found);
    }
}
