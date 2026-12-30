#if !defined(_M_X64) || defined(_M_ARM64EC)
#error This test requires an x64 MSVC target to exercise the SSE2 implementation.
#endif

#define _USE_MATH_DEFINES
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <immintrin.h>
#include <limits>
#include <random>
#include <unordered_map>
#include <utility>
#include <vector>

#define TRANSCRIBE_HAS_BLAS 0
#ifdef TEST_SSE_ONLY
#define __check_isa_support(features, version) false
#endif

enum transcribe_status { TRANSCRIBE_OK };
struct GigaamHParams {
    int pred_hidden, enc_d_model, joint_hidden, joint_n_classes;
};
#include "kernels.h"

using Rng = std::mt19937;

static std::vector<float> noise(Rng & rng, size_t n, float scale) {
    std::uniform_real_distribution<float> sample(-scale, scale);
    std::vector<float> v(n);
    for (auto & x : v) x = sample(rng);
    return v;
}

// The screened argmax must match a full reference pass, including ties.
static bool check_screen(bool available) {
    Rng rng(27);
    int screened = 0;
    for (int trial = 0; trial < 3000; ++trial) {
        const int width   = trial % 3 ? 32 : 320;
        const int classes = trial % 100 == 0 ? 4027 : 1 + trial % 131;
        const int count   = 1 + trial % 5;
        const float ws = std::pow(10.0f, float(int(rng() % 13)) - 6), xs = std::pow(10.0f, float(int(rng() % 13)) - 6);
        auto w = noise(rng, size_t(classes) * width, ws);
        auto b = noise(rng, classes, trial % 2 ? std::min(ws * xs, 1.0e9f) : 0.0f);
        auto x = noise(rng, size_t(count) * width, xs);
        for (auto & v : x) v = std::max(v, 0.0f);
        for (int f = 0; f < count; ++f) x[size_t(f) * width + f] = xs;
        // Make most classes exact copies or one-step neighbours of a few rows,
        // and point some frames at such a row so that the ties are at the top.
        if (trial % 4 != 0) {
            for (int c = 3; c < classes; ++c) {
                const int from = rng() % 3;
                std::copy_n(w.begin() + size_t(from) * width, width, w.begin() + size_t(c) * width);
                b[c] = b[from];
                if (trial % 4 == 2) {
                    float & v = w[size_t(c) * width + rng() % width];
                    v = std::nextafter(v, rng() % 2 ? 1.0e30f : -1.0e30f);
                }
                if (trial % 4 == 3) b[c] = std::nextafter(b[c], rng() % 2 ? 1.0e30f : -1.0e30f);
            }
            for (int j = 0; j < width; ++j) x[j] = std::max(w[j] / ws * xs, 0.0f);
            x[0] = xs;
        }
        optimized::JointScreen screen;
        optimized::ScreenScratch scratch;
        optimized::build_joint_screen(w, b, width, screen);
        std::vector<int> tokens(count, -1);
        const bool ok = optimized::screened_argmax(screen, w, b, x.data(), count, width, scratch, tokens.data());
        if (ok != available) { std::fprintf(stderr, "Unexpected screen availability in trial %d\n", trial); return false; }
        if (!ok) continue;
        screened += count;
        std::vector<float> scores(classes);
        for (int f = 0; f < count; ++f) {
            reference::matvec_add(w.data(), b.data(), x.data() + size_t(f) * width, classes, width, scores.data());
            // The scratch buffer still holds the bounds of the last pair of frames.
            const int slot = f - (count - 1) / 2 * 2;
            for (int c = 0; slot >= 0 && c < classes; ++c) {
                if (!(scratch.upper[slot * screen.scale.size() + c] >= scores[c])) {
                    std::fprintf(stderr, "Screen bound mismatch in trial %d class %d\n", trial, c);
                    return false;
                }
            }
            // max_element keeps the first maximum, like the original loop.
            if (tokens[f] != std::max_element(scores.begin(), scores.end()) - scores.begin()) {
                std::fprintf(stderr, "Screen mismatch in trial %d frame %d\n", trial, f);
                return false;
            }
        }
    }
    // Unsafe input must be left to the full pass.
    auto w = noise(rng, 9 * 32, 1.0f), b = noise(rng, 9, 1.0f);
    optimized::JointScreen screen;
    optimized::ScreenScratch scratch;
    int token;
    for (float peak : {0.0f, 1.0e-20f, 1.0e20f, std::numeric_limits<float>::infinity()}) {
        std::vector<float> x(32, 0.0f);
        x[7] = peak;
        optimized::build_joint_screen(w, b, 32, screen);
        if (optimized::screened_argmax(screen, w, b, x.data(), 1, 32, scratch, &token)) { std::fprintf(stderr, "Unsafe frame %g was screened\n", peak); return false; }
    }
    for (float bad : {std::numeric_limits<float>::quiet_NaN(), std::numeric_limits<float>::infinity(), 1.0e20f}) {
        auto w2 = w, b2 = b;
        w2[40] = b2[3] = bad;
        optimized::build_joint_screen(w2, b, 32, screen);
        if (!screen.scale.empty()) { std::fprintf(stderr, "Unsafe weight %g was accepted\n", bad); return false; }
        optimized::build_joint_screen(w, b2, 32, screen);
        if (!screen.scale.empty()) { std::fprintf(stderr, "Unsafe weight %g was accepted\n", bad); return false; }
    }
    std::printf("Screened argmax matches for %d frames\n", screened);
    return true;
}

template<class Host>
static void fill_host(Host & host, unsigned seed, const GigaamHParams & hp) {
    Rng rng(seed);
    const size_t H = hp.pred_hidden, J = hp.joint_hidden, C = hp.joint_n_classes, E = hp.enc_d_model;
    host.pred_embed   = noise(rng, C * H, 1.0f);
    host.lstm_Wx      = { noise(rng, 4 * H * H, 0.5f) };
    host.lstm_Wh      = { noise(rng, 4 * H * H, 0.5f) };
    host.lstm_b       = { noise(rng, 4 * H, 0.5f) };
    host.joint_enc_w  = noise(rng, J * E, 0.3f);
    host.joint_enc_b  = noise(rng, J, 0.3f);
    host.joint_pred_w = noise(rng, J * H, 0.3f);
    host.joint_pred_b = noise(rng, J, 0.3f);
    host.joint_out_w  = noise(rng, C * J, 0.5f);
    host.joint_out_b  = noise(rng, C, 0.3f);
    host.joint_out_b[C - 1] += float(seed % 7);  // vary how often blank wins
}

// Compare complete greedy decodes, including several tokens on one frame.
static bool check_greedy(bool available) {
    size_t tokens = 0, repeats = 0, unlimited = 0;
    for (unsigned seed = 0; seed < 400; ++seed) {
        const GigaamHParams hp = { 32, 48, seed % 5 ? 32 : 40, 37 };
        reference::HostDecoderWeights a;
        optimized::HostDecoderWeights b;
        fill_host(a, seed, hp);
        fill_host(b, seed, hp);
        optimized::build_joint_screen(b.joint_out_w, b.joint_out_b, hp.joint_hidden, b.joint_screen);
        if (b.joint_screen.scale.empty() == (available && hp.joint_hidden == 32)) { std::fprintf(stderr, "Unexpected screen availability for seed %u\n", seed); return false; }
        const int frames = 1 + seed % 90;
        Rng rng(seed + 1000);
        const auto encoded = noise(rng, size_t(frames) * hp.enc_d_model, 1.0f);
        bool bounded = false;
        // Zero means no limit. Only try it once a high limit is known to end.
        for (int limit : {1, 2, 3, 10, 50, 0}) {
            if (limit == 0 && !bounded) continue;
            std::vector<int> ta, fa, tb, fb;
            reference::decode_rnnt_greedy(a, hp, encoded.data(), frames, limit, ta, fa);
            optimized::decode_rnnt_greedy(b, hp, encoded.data(), frames, limit, tb, fb);
            if (ta != tb || fa != fb) {
                std::fprintf(stderr, "Greedy mismatch for seed %u limit %d\n", seed, limit);
                return false;
            }
            int longest = 0, run = 0;
            for (size_t i = 0; i < fa.size(); ++i) {
                run = i && fa[i] == fa[i - 1] ? run + 1 : 1;
                longest = std::max(longest, run);
                repeats += run > 1;
            }
            tokens += ta.size();
            if (limit == 50) bounded = longest < 50;
            unlimited += limit == 0;
        }
    }
    std::printf("Greedy decode matches for %zu tokens, %zu repeats, %zu unlimited runs\n", tokens, repeats, unlimited);
    std::fflush(stdout);
    if (!repeats || !unlimited) std::fprintf(stderr, "Greedy cases lack coverage: %zu repeats, %zu unlimited\n", repeats, unlimited);
    return repeats > 0 && unlimited > 0;
}

int main() {
#if _MSC_VER >= 1944 && !defined(__clang__)
    const bool wide = __check_isa_support(__IA_SUPPORT_VECTOR256, 0);
#else
    const bool wide = false;
#endif
    std::puts(wide ? "AVX2 + SSE2 tails" : "SSE2 only");
    if (!check_screen(wide) || !check_greedy(wide)) {
        std::fprintf(stderr, "Decoder check failed\n");
        return 1;
    }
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
        // Cover complete blocks and every possible row remainder with and without bias.
        const int rows = 4 + n % 4;
        std::vector<float> matrix(rows * n), bias(rows), ref(rows), result(rows);
        for (auto & v : matrix) v = sample(rng);
        for (auto & v : bias) v = sample(rng);
        for (bool use_bias : {false, true}) {
            const float * b = use_bias ? bias.data() : nullptr;
            reference::matvec_add(matrix.data(), b, x, rows, n, ref.data());
            optimized::matvec_add(matrix.data(), b, x, rows, n, result.data());
            if (std::memcmp(ref.data(), result.data(), rows * sizeof(float))) {
                std::fprintf(stderr, "Matrix mismatch at width %d, rows %d\n", n, rows);
                return 1;
            }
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
