#include "point.h"

int main(void) {
    Point p = {1.0, 2.0};
    dx_translate(&p, 3.0, -1.0);
    const uint8_t bytes[] = {42, 7};
    return !(p.x == 4.0 && p.y == 1.0 &&
             dx_first(bytes, sizeof bytes, true) == 42 &&
             dx_first(bytes, sizeof bytes, false) == 0);
}
