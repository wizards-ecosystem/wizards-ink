#include <stdio.h>

/* Leaves a file at TOUCH_PATH the moment the library is loaded, before any of its functions is called. */
__attribute__((constructor)) static void touch_on_load(void) {
    FILE *mark = fopen(TOUCH_PATH, "w");
    if (mark) {
        fclose(mark);
    }
}

long long wzk_touch(void) { return 7; }
