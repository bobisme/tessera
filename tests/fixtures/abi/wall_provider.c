#include "tessera_abi.h"

TesseraAbiStatus tessera_provider_wall_now_v1(const TesseraAbiDescriptor *request,
                                              size_t size, TesseraAbiScalar *output)
{
    static uint64_t calls;
    if (size != sizeof(*request) || request->descriptor_size != size ||
        request->major != TESSERA_ABI_MAJOR || request->byte_order != TESSERA_LITTLE_ENDIAN ||
        request->pointer_bits != 64 || request->size_bits != 64 ||
        request->required_features != (TESSERA_FEATURE_SCALAR | TESSERA_FEATURE_STATUS)) {
        return (TesseraAbiStatus){ .tag = TESSERA_STATUS_ABI_ERROR, .code = TESSERA_BAD_TARGET };
    }
    *output = (TesseraAbiScalar){ .kind = TESSERA_KIND_I64, .bits = 101 + calls++ };
    if (calls == 3) {
        output->kind = TESSERA_KIND_BOOL;
    } else if (calls == 4) {
        return (TesseraAbiStatus){ .tag = 99 };
    }
    return (TesseraAbiStatus){0};
}
