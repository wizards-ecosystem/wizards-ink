#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef long long (*visit_fn)(void *ctx, long long index, long long value);

static visit_fn retained_fn;
static void *retained_ctx;
static long long live;

double cb_measure(double value, double (*measure)(void *, double), void *ctx) {
    return measure(ctx, value);
}

long long cb_each(long long n, visit_fn visit, void *ctx) {
    long long i;
    for (i = 0; i < n; i++) {
        if (visit(ctx, i, i * i) != 0) {
            return -1;
        }
    }
    return n;
}

long long cb_len(const char *text) { return (long long)strlen(text); }

long long cb_fill(unsigned char *dst, size_t cap, unsigned char byte, size_t count) {
    if (count > cap) {
        return -7;
    }
    memset(dst, byte, count);
    return (long long)count;
}

long long cb_lie(unsigned char *dst, size_t cap) {
    memset(dst, 0, cap);
    return (long long)cap + 1;
}

int cb_status(int code) { return code; }

int32_t cb_wide(uint32_t a, int8_t b) { return (int32_t)(a / 2) + b; }

double cb_scale(double x, float f) { return x * (double)f; }

void *cb_open(long long n) {
    long long *cell;
    if (n < 0) {
        return 0;
    }
    cell = malloc(sizeof *cell);
    *cell = n;
    live++;
    return cell;
}

long long cb_value(void *handle) { return *(long long *)handle; }

int cb_close(void *handle) {
    free(handle);
    live--;
    return 0;
}

long long cb_live(void) { return live; }

void cb_retain(visit_fn visit, void *ctx) {
    retained_fn = visit;
    retained_ctx = ctx;
}

long long cb_fire(long long n) { return retained_fn ? retained_fn(retained_ctx, n, n) : -1; }

long long cb_add(long long a, long long b) { return a + b; }

long long cb_half(long long n) { return n < 0 ? -7 : n / 2; }

struct fire {
    visit_fn visit;
    void *ctx;
};

static void *fire_main(void *arg) {
    struct fire *fire = arg;
    fire->visit(fire->ctx, 1, 1);
    return 0;
}

long long cb_thread(visit_fn visit, void *ctx) {
    pthread_t thread;
    struct fire fire = {visit, ctx};
    pthread_create(&thread, 0, fire_main, &fire);
    pthread_join(thread, 0);
    return 0;
}
