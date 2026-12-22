/* LLVM's Compression.cpp calls zlib and zstd to compress debug sections and
 * remarks. tessera-llvm never asks for either, so it links these instead of
 * both libraries. Reaching one is a bug: stop. */
#include <stdlib.h>
#define NEVER(name) void name(void) { abort(); }
NEVER(compress2) NEVER(uncompress) NEVER(compressBound) NEVER(crc32)
NEVER(ZSTD_isError) NEVER(ZSTD_getErrorName) NEVER(ZSTD_freeCCtx)
NEVER(ZSTD_decompress) NEVER(ZSTD_createCCtx) NEVER(ZSTD_compressBound)
NEVER(ZSTD_compress2) NEVER(ZSTD_CCtx_setParameter)
