#if !defined(_M_X64) || defined(_M_ARM64EC)
#error This test requires an x64 MSVC target to exercise the SSE2 implementation.
#endif

#define _USE_MATH_DEFINES
#include <cmath>
#include <cstdio>
#include <cstring>
#include <emmintrin.h>
#include <limits>
#include <random>
#include <vector>

#define TRANSCRIBE_HAS_BLAS 0
#include "kernels.h"

int main() {
    std::mt19937 rng(832);
    std::uniform_real_distribution<float> sample(-1, 1);
    for (int n = 1; n <= 2048; ++n) {
        // Offset both inputs so an aligned-load assumption fails here.
        std::vector<float> weights(n + 1), frames(4 * n + 1);
        for (auto & x : weights) x = sample(rng);
        for (auto & x : frames) x = sample(rng);
        const float * w = weights.data() + 1;
        const float * x = frames.data() + 1;
        float expected[4], actual[4];
        reference::dot4_f32(w, x, n, expected);
        optimized::dot4_f32(w, x, n, actual);
        const float single = optimized::dot_f32(w, x, n);
        if (std::memcmp(expected, actual, sizeof(actual)) || std::memcmp(expected, &single, sizeof(single))) {
            std::fprintf(stderr, "Dot product mismatch at width %d\n", n);
            return 1;
        }
    }

    const optimized::Roots320 roots;
    for (int n : {1, 5, 16, 80, 319, 320, 512}) {
        for (int trial = 0; trial < 103; ++trial) {
            std::vector<float> a(2 * n), expected(8 * n), actual(8 * n);
            // Trial zero is silence. Exercise both ends of the input before random data.
            if (trial == 1) a[0] = 1.0f;
            if (trial == 2) a[n - 1] = std::numeric_limits<float>::denorm_min();
            if (trial >= 3) {
                for (auto & x : a) x = sample(rng);
            }
            auto b = a;
            reference::mixed_radix_fft(a.data(), n, expected.data());
            if (n == 320) {
                optimized::mixed_radix_fft<true>(b.data(), n, actual.data(), roots);
            } else {
                optimized::mixed_radix_fft<false>(b.data(), n, actual.data(), roots);
            }
            if (std::memcmp(expected.data(), actual.data(), 2 * n * sizeof(float))) {
                std::fprintf(stderr, "FFT mismatch at size %d trial %d\n", n, trial);
                return 1;
            }
        }
    }
    std::puts("Bitwise match for 2048 vector widths, 103 optimized FFTs and 618 fallback FFTs");
}
