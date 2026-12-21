/*
 * paw_nv12.h - tight NV12 -> packed BGRA conversion for the phone-as-webcam
 * macOS front-end preview.
 *
 * The Rust host publishes tightly packed NV12 frames (w*h Y bytes followed by
 * w*h/2 interleaved U/V bytes) through the shared-memory contract in
 * crates/sinks/src/shm.rs. This header turns one frame into BGRA8
 * (B, G, R, A in memory order, which is what CoreGraphics wants for
 * kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst).
 *
 * Colour conversion is BT.601 limited range ("video range"), fixed point with
 * 8 fractional bits and 256-entry lookup tables, built once by
 * paw_nv12_tables_init(). All functions are header-only `static inline` so the
 * Swift bridging header (paw_atomic.h) can include this file without a
 * separate translation unit.
 */
#ifndef PAW_NV12_H
#define PAW_NV12_H

#include <stddef.h>
#include <stdint.h>

typedef struct PawNv12Tables {
    int32_t y[256];
    int32_t r[256];
    int32_t gu[256];
    int32_t gv[256];
    int32_t b[256];
    int ready;
} PawNv12Tables;

static inline int32_t paw_scale_256(double value) {
    const double scaled = value * 256.0;
    return (int32_t)(scaled >= 0.0 ? scaled + 0.5 : scaled - 0.5);
}

static inline uint8_t paw_clamp_u8(int32_t value) {
    if (value < 0) {
        return 0;
    }
    if (value > 255) {
        return 255;
    }
    return (uint8_t)value;
}

/* Return the initialized lookup tables. Idempotent; uses a function-local
 * static so the tables are emitted with this inline function. */
static inline PawNv12Tables *paw_nv12_tables(void) {
    static PawNv12Tables tables;
    if (tables.ready) {
        return &tables;
    }
    for (int i = 0; i < 256; i++) {
        const double c = (double)(i - 128);
        /* Luma is intentionally left unclamped: the chroma terms are added
         * before the final clamp, so Y=255 with negative V/U (or Y=0 with
         * positive chroma) can still land inside 0..255. */
        tables.y[i] = paw_scale_256(1.164383 * (double)(i - 16));
        tables.r[i] = paw_scale_256(1.596027 * c);
        tables.gu[i] = paw_scale_256(-0.391762 * c);
        tables.gv[i] = paw_scale_256(-0.812968 * c);
        tables.b[i] = paw_scale_256(2.017232 * c);
    }
    tables.ready = 1;
    return &tables;
}

/* Build the Y/U/V lookup tables. Idempotent; call once before heavy use. */
static inline void paw_nv12_tables_init(void) {
    (void)paw_nv12_tables();
}

/*
 * Convert one NV12 frame to BGRA8.
 *   y_plane  : width*height luma bytes (row stride == width)
 *   uv_plane : width*height/2 interleaved U,V bytes (row stride == width)
 *   bgra     : width*height*4 output bytes (row stride == width*4)
 * width and height must be positive and even; anything else is ignored.
 */
static inline void paw_nv12_to_bgra(const uint8_t *y_plane,
                                    const uint8_t *uv_plane,
                                    uint8_t *bgra,
                                    int32_t width,
                                    int32_t height) {
    if (!y_plane || !uv_plane || !bgra || width <= 0 || height <= 0 ||
        (width & 1) != 0 || (height & 1) != 0) {
        return;
    }
    const PawNv12Tables *tables = paw_nv12_tables();
    const size_t w = (size_t)width;
    for (int32_t y = 0; y < height; y++) {
        const uint8_t *y_row = y_plane + (size_t)y * w;
        const uint8_t *uv_row = uv_plane + (size_t)(y >> 1) * w;
        uint8_t *dst = bgra + (size_t)y * w * 4;
        for (int32_t x = 0; x < width; x += 2) {
            const int32_t u = uv_row[x];
            const int32_t v = uv_row[x + 1];
            const int32_t bu = tables->b[u];
            const int32_t gu = tables->gu[u];
            const int32_t rv = tables->r[v];
            const int32_t gv = tables->gv[v];
            const int32_t y0 = tables->y[y_row[x]];
            const int32_t y1 = tables->y[y_row[x + 1]];
            dst[0] = paw_clamp_u8((y0 + bu) >> 8);
            dst[1] = paw_clamp_u8((y0 + gu + gv) >> 8);
            dst[2] = paw_clamp_u8((y0 + rv) >> 8);
            dst[3] = 255;
            dst[4] = paw_clamp_u8((y1 + bu) >> 8);
            dst[5] = paw_clamp_u8((y1 + gu + gv) >> 8);
            dst[6] = paw_clamp_u8((y1 + rv) >> 8);
            dst[7] = 255;
            dst += 8;
        }
    }
}

#endif /* PAW_NV12_H */
