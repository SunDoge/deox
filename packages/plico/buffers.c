// Plico's export_buffers! ABI for wasm32. Static storage is owned by one
// instance. A call into Deox borrows two disjoint buffers until it returns.
#include <stdint.h>
#include <stddef.h>

enum { CAPACITY = 65536 };
static uint8_t input[CAPACITY], output[CAPACITY];

extern size_t deox_ui(uint32_t action, const uint8_t *snapshot, size_t len,
                      uint8_t *dest, size_t capacity);

#define EXPORT(name) __attribute__((export_name(#name))) uint32_t name
EXPORT(abi_version)(void) { return 0x44580001; }
EXPORT(buffer_capacity)(void) { return CAPACITY; }
EXPORT(input_ptr)(void) { return (uintptr_t)input; }
EXPORT(output_ptr)(void) { return (uintptr_t)output; }

EXPORT(update_ui)(uint32_t len) {
    if (len < 4 || len > CAPACITY) return 0;
    uint32_t action = (uint32_t)input[0] | (uint32_t)input[1] << 8 |
                      (uint32_t)input[2] << 16 | (uint32_t)input[3] << 24;
    return deox_ui(action, input + 4, len - 4, output, CAPACITY);
}
