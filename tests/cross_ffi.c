// Link the exports and satisfy the import in examples/ffi/math.dx.
#include <stdbool.h>
#include <stddef.h>

typedef struct {
    unsigned char tag;
    int value;
    size_t count;
} Sample;

extern void dx_update(Sample *, const unsigned char *, size_t);
extern unsigned char dx_first(const unsigned char *, size_t, bool);

int rust_sum(const unsigned char *data, size_t len) {
    int sum = 0;
    for (size_t i = 0; i < len; i++) sum += data[i];
    return sum;
}

int main(void) {
    Sample sample = {255, 30, 0};
    unsigned char bytes[] = {5, 7};
    dx_update(&sample, bytes, 2);
    if (sample.count != 2 || sample.tag != 255 ||
        dx_first(bytes, 2, true) != 5 || dx_first(bytes, 0, false) != 0) {
        return 1;
    }
    return sample.value;
}
