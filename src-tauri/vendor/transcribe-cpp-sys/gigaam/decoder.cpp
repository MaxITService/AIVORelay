// arch/gigaam/decoder.cpp - GigaAM RNN-T / CTC greedy decode on host.
//
// The decoder is tiny (1 LSTM layer of 320, single joint linear) so per-step
// compute fits in CPU cache; running on host avoids backend dispatch overhead
// for the inner symbol-loop. PyTorch nn.LSTM stores gate weights concatenated
// [4*hidden, hidden] in (i, f, g, o) order; the converter emits Wx/Wh in that
// layout and collapses bias_ih + bias_hh into one [4*hidden] bias, which the
// host LSTM step reads directly.

#include "decoder.h"

#include "ggml-backend.h"
#include "ggml.h"
#include "gigaam.h"
#include "transcribe-debug.h"
#include "transcribe-log.h"
#include "weights.h"

#if TRANSCRIBE_HAS_BLAS
#    ifdef __APPLE__
#        include <Accelerate/Accelerate.h>
#    else
#        include <cblas.h>
#    endif
#endif

#if defined(_M_X64) && !defined(_M_ARM64EC) && !TRANSCRIBE_HAS_BLAS
#    include <immintrin.h>
#    if _MSC_VER < 1944 && !defined(__clang__)
// Without this the build succeeds but quietly loses the fast AVX2 decoder.
#        error "GigaAM needs Visual Studio 2022 17.14 or newer"
#    endif
#endif

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <limits>
#include <unordered_map>
#include <utility>
#include <vector>

namespace transcribe::gigaam {

namespace {

// Copy a ggml tensor's data into a host f32 vector, dequantizing if needed.
// F32 takes the fast path; F16/BF16/Q*/IQ* stage raw bytes off the backend and
// walk ggml's to_float trait. Runs once at load time, so the per-step hot path
// pays nothing.
void readback_f32(const ggml_tensor * t, std::vector<float> & out) {
    if (t == nullptr) {
        out.clear();
        return;
    }
    const size_t n = static_cast<size_t>(ggml_nelements(t));
    out.assign(n, 0.0f);
    if (n == 0) {
        return;
    }

    if (t->type == GGML_TYPE_F32) {
        ggml_backend_tensor_get(t, out.data(), 0, n * sizeof(float));
        return;
    }

    const auto * tt = ggml_get_type_traits(t->type);
    if (tt == nullptr || tt->to_float == nullptr) {
        log_msg(TRANSCRIBE_LOG_LEVEL_ERROR, "gigaam decoder: tensor \"%s\" type %s has no to_float", t->name,
                ggml_type_name(t->type));
        out.clear();
        return;
    }
    const size_t         nbytes = ggml_nbytes(t);
    std::vector<uint8_t> raw(nbytes);
    ggml_backend_tensor_get(t, raw.data(), 0, nbytes);
    tt->to_float(raw.data(), out.data(), static_cast<int64_t>(n));
}

inline float sigmoidf(float x) {
    return 1.0f / (1.0f + std::exp(-x));
}

#if !TRANSCRIBE_HAS_BLAS
#if defined(_M_X64) && !defined(_M_ARM64EC)
#if _MSC_VER >= 1944 && !defined(__clang__)
// Keep AVX instructions out of the baseline code even with link-time optimization.
#pragma warning(push)
#pragma warning(disable: 4752)
inline __m128 fold_halves(__m256 v) {
    return _mm_add_ps(_mm256_castps256_ps128(v), _mm256_extractf128_ps(v, 1));
}

template<int Frames>
__declspec(noinline) void score_wide(const float * weights, const float * frames, int width, float * result) {
    static_assert(Frames == 1 || Frames == 4);
    const auto product = [&](int f, int j) {
        return _mm256_mul_ps(_mm256_loadu_ps(weights + j),
                             _mm256_loadu_ps(frames + static_cast<size_t>(f) * width + j));
    };
    auto s0 = _mm256_setzero_ps();
    if constexpr (Frames == 1) {
        for (int j = 0; j < width; j += 8) {
            s0 = _mm256_add_ps(s0, product(0, j));
        }
        const auto pairs = _mm_hadd_ps(fold_halves(s0), _mm_setzero_ps());
        _mm_store_ss(result, _mm_hadd_ps(pairs, pairs));
    } else {
        auto s1 = s0, s2 = s0, s3 = s0;
        for (int j = 0; j < width; j += 8) {
            s0 = _mm256_add_ps(s0, product(0, j));
            s1 = _mm256_add_ps(s1, product(1, j));
            s2 = _mm256_add_ps(s2, product(2, j));
            s3 = _mm256_add_ps(s3, product(3, j));
        }
        // Each horizontal add keeps the reference order (0 + 1) + (2 + 3).
        _mm_storeu_ps(result, _mm_hadd_ps(_mm_hadd_ps(fold_halves(s0), fold_halves(s1)),
                                          _mm_hadd_ps(fold_halves(s2), fold_halves(s3))));
    }
    _mm256_zeroupper();
}

struct ScreenFrame {
    float scale;  // zero when the frame cannot be screened
    float norm;   // upper bound on |quantized frame|
    float error;  // upper bound on |frame - quantized frame|, plus rounding
};

// Quantize one non-negative joint vector to 0..127. Seven bits keep the sums
// of adjacent int8 products inside int16.
__declspec(noinline) ScreenFrame quantize_frame(const float * x, int width, uint8_t * out) {
    __m256 peaks = _mm256_setzero_ps();
    for (int j = 0; j < width; j += 8) {
        peaks = _mm256_max_ps(peaks, _mm256_loadu_ps(x + j));
    }
    float lanes[8];
    _mm256_storeu_ps(lanes, peaks);
    const float peak = *std::max_element(lanes, lanes + 8);
    ScreenFrame result = {};
    // Outside this range the arithmetic below could overflow or underflow.
    if (peak >= 1.0e-10f && peak <= 1.0e10f) {
        result.scale       = peak / 127.0f;
        const auto scale   = _mm256_set1_ps(result.scale);
        const auto inverse = _mm256_set1_ps(127.0f / peak);
        auto       norm    = _mm256_setzero_ps();
        auto       error   = _mm256_setzero_ps();
        for (int j = 0; j < width; j += 32) {
            __m256i q[4];
            for (int k = 0; k < 4; ++k) {
                const auto value  = _mm256_loadu_ps(x + j + 8 * k);
                q[k]              = _mm256_cvtps_epi32(_mm256_mul_ps(value, inverse));
                const auto approx = _mm256_mul_ps(_mm256_cvtepi32_ps(q[k]), scale);
                const auto delta  = _mm256_sub_ps(value, approx);
                norm              = _mm256_add_ps(norm, _mm256_mul_ps(approx, approx));
                error             = _mm256_add_ps(error, _mm256_mul_ps(delta, delta));
            }
            const auto bytes = _mm256_packus_epi16(_mm256_packs_epi32(q[0], q[1]), _mm256_packs_epi32(q[2], q[3]));
            const auto order = _mm256_setr_epi32(0, 4, 1, 5, 2, 6, 3, 7);
            _mm256_storeu_si256(reinterpret_cast<__m256i *>(out + j), _mm256_permutevar8x32_epi32(bytes, order));
        }
        float norms[8], errors[8], norm2 = 0.0f, error2 = 0.0f;
        _mm256_storeu_ps(norms, norm);
        _mm256_storeu_ps(errors, error);
        for (int k = 0; k < 8; ++k) {
            norm2 += norms[k];
            error2 += errors[k];
        }
        // 1e-4 * norm covers rounding in the reference dot product (about 45
        // operations deep) and in the approximate score, with a wide margin.
        result.norm  = std::sqrt(norm2) * 1.001f;
        result.error = std::sqrt(error2) * 1.001f + result.norm * 1.0e-4f;
    }
    _mm256_zeroupper();
    return result;
}

// By Cauchy-Schwarz, |w.x - w'.x'| <= |w| |x - x'| + |w - w'| |x'|. Write the
// upper bound of every class and store the best lower bound of each frame.
template<int Frames>
__declspec(noinline) void screen_classes(const JointScreen & screen, const uint8_t * quantized,
                                         const ScreenFrame * frames, int width, float * upper, float * best) {
    const int  classes = static_cast<int>(screen.scale.size());
    const auto ones    = _mm256_set1_epi16(1);
    __m128     floors[Frames];
    for (auto & v : floors) v = _mm_set1_ps(-std::numeric_limits<float>::infinity());
    for (int c = 0; c < classes; c += 4) {
        const int8_t * rows = screen.weights.data() + static_cast<size_t>(c) * width;
        const auto scale    = _mm_loadu_ps(screen.scale.data() + c);
        const auto norm     = _mm_loadu_ps(screen.norm.data() + c);
        const auto residual = _mm_loadu_ps(screen.residual.data() + c);
        const auto bias     = _mm_loadu_ps(screen.bias.data() + c);
        const auto slack    = _mm_loadu_ps(screen.slack.data() + c);
        for (int f = 0; f < Frames; ++f) {
            const uint8_t * x = quantized + static_cast<size_t>(f) * width;
            const auto product = [&](int row, int j) {
                const auto w = _mm256_loadu_si256(
                    reinterpret_cast<const __m256i *>(rows + static_cast<size_t>(row) * width + j));
                const auto value = _mm256_loadu_si256(reinterpret_cast<const __m256i *>(x + j));
                return _mm256_madd_epi16(_mm256_maddubs_epi16(value, w), ones);
            };
            auto s0 = _mm256_setzero_si256(), s1 = s0, s2 = s0, s3 = s0;
            for (int j = 0; j < width; j += 32) {
                s0 = _mm256_add_epi32(s0, product(0, j));
                s1 = _mm256_add_epi32(s1, product(1, j));
                s2 = _mm256_add_epi32(s2, product(2, j));
                s3 = _mm256_add_epi32(s3, product(3, j));
            }
            const auto halves = _mm256_hadd_epi32(_mm256_hadd_epi32(s0, s1), _mm256_hadd_epi32(s2, s3));
            const auto total  = _mm_add_epi32(_mm256_castsi256_si128(halves), _mm256_extracti128_si256(halves, 1));
            const auto score  = _mm_add_ps(
                _mm_mul_ps(_mm_cvtepi32_ps(total), _mm_mul_ps(scale, _mm_set1_ps(frames[f].scale))), bias);
            const auto error = _mm_add_ps(_mm_add_ps(_mm_mul_ps(norm, _mm_set1_ps(frames[f].error)),
                                                    _mm_mul_ps(residual, _mm_set1_ps(frames[f].norm))), slack);
            _mm_storeu_ps(upper + static_cast<size_t>(f) * classes + c, _mm_add_ps(score, error));
            floors[f] = _mm_max_ps(floors[f], _mm_sub_ps(score, error));
        }
    }
    for (int f = 0; f < Frames; ++f) {
        float lanes[4];
        _mm_storeu_ps(lanes, floors[f]);
        best[f] = *std::max_element(lanes, lanes + 4);
    }
    _mm256_zeroupper();
}
#pragma warning(pop)
#endif

// x64 guarantees SSE2. Map the original eight accumulators to two registers
// per frame and retain the reference reduction tree, including scalar tails.
template<int Frames>
inline void score_frames(const float * weights, const float * frames, int width, float * result) {
#if _MSC_VER >= 1944 && !defined(__clang__)
    if (width % 8 == 0 && __check_isa_support(__IA_SUPPORT_VECTOR256, 0)) {
        score_wide<Frames>(weights, frames, width, result);
        return;
    }
#endif
    __m128 low[Frames]  = {};
    __m128 high[Frames] = {};
    const int end = width - width % 8;
    for (int j = 0; j < end; j += 8) {
        const auto left  = _mm_loadu_ps(weights + j);
        const auto right = _mm_loadu_ps(weights + j + 4);
        for (int f = 0; f < Frames; ++f) {
            const float * x = frames + static_cast<size_t>(f) * width + j;
            low[f]  = _mm_add_ps(low[f], _mm_mul_ps(left, _mm_loadu_ps(x)));
            high[f] = _mm_add_ps(high[f], _mm_mul_ps(right, _mm_loadu_ps(x + 4)));
        }
    }
    for (int f = 0; f < Frames; ++f) {
        float pairs[4];
        _mm_storeu_ps(pairs, _mm_add_ps(low[f], high[f]));
        float sum = (pairs[0] + pairs[1]) + (pairs[2] + pairs[3]);
        for (int j = end; j < width; ++j) {
            sum += weights[j] * frames[static_cast<size_t>(f) * width + j];
        }
        result[f] = sum;
    }
}

inline float dot_f32(const float * a, const float * b, int n) {
    float result;
    score_frames<1>(a, b, n, &result);
    return result;
}

inline void dot4_f32(const float * w, const float * x, int n, float * out) {
    score_frames<4>(w, x, n, out);
}
#else
// Dot product for the no-BLAS build. Eight independent partial sums let the
// compiler vectorize without reassociating floats (a single running sum is a
// serial dependency it may not reorder). With GigaAM Multilingual-v2's
// 4027-class joint, the single-sum loop made decode as slow as encode on x86.
inline float dot_f32(const float * a, const float * b, int n) {
    float acc[8] = { 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f };
    int   j      = 0;
    for (; j + 8 <= n; j += 8) {
        for (int k = 0; k < 8; ++k) {
            acc[k] += a[j + k] * b[j + k];
        }
    }
    float sum = ((acc[0] + acc[4]) + (acc[1] + acc[5])) + ((acc[2] + acc[6]) + (acc[3] + acc[7]));
    for (; j < n; ++j) {
        sum += a[j] * b[j];
    }
    return sum;
}

// out[f] = dot(w, x + f * n) for four frames at once, so each load of w
// feeds four products. Same per-frame summation order as dot_f32.
inline void dot4_f32(const float * w, const float * x, int n, float * out) {
    const float * x0    = x;
    const float * x1    = x + n;
    const float * x2    = x + 2 * static_cast<size_t>(n);
    const float * x3    = x + 3 * static_cast<size_t>(n);
    float         a0[8] = { 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f };
    float         a1[8] = { 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f };
    float         a2[8] = { 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f };
    float         a3[8] = { 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f };
    int           j     = 0;
    for (; j + 8 <= n; j += 8) {
        for (int k = 0; k < 8; ++k) {
            const float wk = w[j + k];
            a0[k] += wk * x0[j + k];
            a1[k] += wk * x1[j + k];
            a2[k] += wk * x2[j + k];
            a3[k] += wk * x3[j + k];
        }
    }
    float *       acc[4] = { a0, a1, a2, a3 };
    const float * xs[4]  = { x0, x1, x2, x3 };
    for (int f = 0; f < 4; ++f) {
        const float * a   = acc[f];
        float         sum = ((a[0] + a[4]) + (a[1] + a[5])) + ((a[2] + a[6]) + (a[3] + a[7]));
        for (int r = j; r < n; ++r) {
            sum += w[r] * xs[f][r];
        }
        out[f] = sum;
    }
}
#endif

// Build the compact joint matrix, or leave it empty if this CPU or these
// weights cannot be screened safely.
void build_joint_screen(const std::vector<float> & weights, const std::vector<float> & bias, int width,
                        JointScreen & out) {
    out = {};
#if defined(_M_X64) && !defined(_M_ARM64EC) && _MSC_VER >= 1944 && !defined(__clang__)
    if (width <= 0 || width > 4096 || width % 32 != 0 || bias.empty() || weights.size() != bias.size() * width ||
        !__check_isa_support(__IA_SUPPORT_VECTOR256, 0)) {
        return;
    }
    const size_t classes = (bias.size() + 3) / 4 * 4;
    JointScreen  screen;
    screen.weights.assign(classes * width, 0);
    screen.scale.assign(classes, 0.0f);
    screen.norm.assign(classes, 0.0f);
    screen.residual.assign(classes, 0.0f);
    screen.slack.assign(classes, 0.0f);
    screen.bias.assign(classes, -std::numeric_limits<float>::infinity());
    for (size_t c = 0; c < bias.size(); ++c) {
        const float * row  = weights.data() + c * width;
        float         peak = 0.0f;
        for (int j = 0; j < width; ++j) {
            if (!std::isfinite(row[j])) return;
            peak = std::max(peak, std::fabs(row[j]));
        }
        if (!(std::fabs(bias[c]) <= 1.0e10f) || (peak != 0.0f && !(peak >= 1.0e-10f && peak <= 1.0e10f))) return;
        const float scale = peak / 127.0f;
        double      norm = 0.0, residual = 0.0;
        for (int j = 0; j < width && peak != 0.0f; ++j) {
            const int    q     = std::clamp(static_cast<int>(std::lround(row[j] / scale)), -127, 127);
            const double delta = static_cast<double>(row[j]) - static_cast<double>(scale) * q;
            screen.weights[c * width + j] = static_cast<int8_t>(q);
            norm += static_cast<double>(row[j]) * row[j];
            residual += delta * delta;
        }
        screen.scale[c]    = scale;
        screen.norm[c]     = static_cast<float>(std::sqrt(norm) * 1.001);
        screen.residual[c] = static_cast<float>(std::sqrt(residual) * 1.001);
        screen.bias[c]     = bias[c];
        screen.slack[c]    = std::fabs(bias[c]) * 1.0e-6f;
    }
    out = std::move(screen);
#else
    (void) weights;
    (void) bias;
    (void) width;
#endif
}

struct ScreenScratch {
    std::vector<uint8_t> quantized;
    std::vector<float>   upper;
};

// Find the argmax of weights @ x + bias for each frame. Classes that might win
// are scored again with the reference dot product, in class order, so results
// and ties match a full pass. Returns false if the caller must do that pass.
bool screened_argmax(const JointScreen & screen, const std::vector<float> & weights, const std::vector<float> & bias,
                     const float * x, int n_frames, int width, ScreenScratch & scratch, int * out) {
#if defined(_M_X64) && !defined(_M_ARM64EC) && _MSC_VER >= 1944 && !defined(__clang__)
    if (screen.scale.empty()) {
        return false;
    }
    const int classes = static_cast<int>(screen.scale.size());
    scratch.quantized.resize(static_cast<size_t>(2) * width);
    scratch.upper.resize(static_cast<size_t>(2) * classes);
    for (int t = 0; t < n_frames;) {
        const int   count = std::min(2, n_frames - t);
        ScreenFrame frames[2];
        float       best[2];
        for (int f = 0; f < count; ++f) {
            frames[f] = quantize_frame(x + static_cast<size_t>(t + f) * width, width,
                                       scratch.quantized.data() + static_cast<size_t>(f) * width);
            if (frames[f].scale == 0.0f) {
                return false;
            }
        }
        const auto scan = count == 2 ? screen_classes<2> : screen_classes<1>;
        scan(screen, scratch.quantized.data(), frames, width, scratch.upper.data(), best);
        for (int f = 0; f < count; ++f) {
            const float * upper     = scratch.upper.data() + static_cast<size_t>(f) * classes;
            const float * frame     = x + static_cast<size_t>(t + f) * width;
            const auto    threshold = _mm_set1_ps(best[f]);
            int           winner    = -1;
            float         value     = 0.0f;
            for (int c = 0; c < classes; c += 4) {
                const int mask = _mm_movemask_ps(_mm_cmpge_ps(_mm_loadu_ps(upper + c), threshold));
                for (int k = 0; mask >> k; ++k) {
                    if (mask >> k & 1) {
                        const int   i     = c + k;
                        const float score = dot_f32(weights.data() + static_cast<size_t>(i) * width, frame, width) + bias[i];
                        if (winner < 0 || score > value) {
                            winner = i;
                            value  = score;
                        }
                    }
                }
            }
            if (winner < 0) {
                return false;
            }
            out[t + f] = winner;
        }
        t += count;
    }
    return true;
#else
    (void) screen;
    (void) weights;
    (void) bias;
    (void) x;
    (void) n_frames;
    (void) width;
    (void) scratch;
    (void) out;
    return false;
#endif
}

#else
struct ScreenScratch {};
#endif  // !TRANSCRIBE_HAS_BLAS

// y = W @ x + b, where W is [out, in] row-major (numpy shape), x is
// [in], b is [out]. b may be nullptr to skip the add.
void matvec_add(const float * W, const float * b, const float * x, int out, int in_dim, float * y) {
#if TRANSCRIBE_HAS_BLAS
    if (b != nullptr) {
        std::memcpy(y, b, static_cast<size_t>(out) * sizeof(float));
    } else {
        std::fill(y, y + out, 0.0f);
    }
    cblas_sgemv(CblasRowMajor, CblasNoTrans, out, in_dim, 1.0f, W, in_dim, x, 1, 1.0f, y, 1);
#elif defined(_M_X64) && !defined(_M_ARM64EC)
    int i = 0;
    for (; i <= out - 4; i += 4) {
        dot4_f32(x, W + static_cast<size_t>(i) * in_dim, in_dim, y + i);
        if (b) {
            for (int k = i; k < i + 4; ++k) y[k] = b[k] + y[k];
        }
    }
    for (; i < out; ++i) {
        const float * row = W + static_cast<size_t>(i) * in_dim;
        y[i]              = ((b != nullptr) ? b[i] : 0.0f) + dot_f32(row, x, in_dim);
    }
#else
    for (int i = 0; i < out; ++i) {
        const float * row = W + static_cast<size_t>(i) * in_dim;
        y[i]              = ((b != nullptr) ? b[i] : 0.0f) + dot_f32(row, x, in_dim);
    }
#endif
}

}  // namespace

// Build host buffers for the predictor + joint weights. Reads back from
// the backend exactly once at load time; the decode loop then iterates
// the host floats.
transcribe_status build_host_decoder_weights(const GigaamWeights & w,
                                             const GigaamHParams & hp,
                                             HostDecoderWeights &  out) {
    if (hp.head_kind == HeadKind::CTC) {
        readback_f32(w.ctc_head.weight, out.ctc_w);
        readback_f32(w.ctc_head.bias, out.ctc_b);
        return TRANSCRIBE_OK;
    }
    // RNN-T.
    readback_f32(w.predictor.embed_w, out.pred_embed);
    out.lstm_Wx.resize(hp.pred_n_layers);
    out.lstm_Wh.resize(hp.pred_n_layers);
    out.lstm_b.resize(hp.pred_n_layers);
    for (int i = 0; i < hp.pred_n_layers; ++i) {
        readback_f32(w.predictor.lstm[i].Wx, out.lstm_Wx[i]);
        readback_f32(w.predictor.lstm[i].Wh, out.lstm_Wh[i]);
        readback_f32(w.predictor.lstm[i].b, out.lstm_b[i]);
    }
    readback_f32(w.joint.enc_w, out.joint_enc_w);
    readback_f32(w.joint.enc_b, out.joint_enc_b);
    readback_f32(w.joint.pred_w, out.joint_pred_w);
    readback_f32(w.joint.pred_b, out.joint_pred_b);
    readback_f32(w.joint.out_w, out.joint_out_w);
    readback_f32(w.joint.out_b, out.joint_out_b);
#if !TRANSCRIBE_HAS_BLAS
    build_joint_screen(out.joint_out_w, out.joint_out_b, hp.joint_hidden, out.joint_screen);
#endif
    return TRANSCRIBE_OK;
}

// One LSTM step (single batch). Returns the new hidden vector (= LSTM
// output) into `h_out`, and the new cell state into `c_out`. Inputs:
//   x:      [pred_hidden] embedding (or zero on the first step)
//   h_prev: [pred_hidden]
//   c_prev: [pred_hidden]
//   Wx:     [4*pred_hidden, pred_hidden] flat row-major
//   Wh:     [4*pred_hidden, pred_hidden]
//   b:      [4*pred_hidden] (already collapsed bias_ih + bias_hh)
// Gate order is PyTorch (i, f, g, o), each block size `pred_hidden`.
// b + Wx @ embedding depends only on the token, so one decode keeps it for
// tokens it has already seen. Key -1 is the zero input of the first step.
using InputTerms = std::unordered_map<int, std::vector<float>>;

static void lstm_step(const float * x,
                      const float * h_prev,
                      const float * c_prev,
                      const float * Wx,
                      const float * Wh,
                      const float * b,
                      int           H,
                      float *       h_out,
                      float *       c_out,
                      float *       scratch_gates,
                      InputTerms &  input_terms,
                      int           token) {
    // scratch_gates: [4*H]. Compute Wx @ x + Wh @ h_prev + b in place.
#if TRANSCRIBE_HAS_BLAS
    std::memcpy(scratch_gates, b, static_cast<size_t>(4 * H) * sizeof(float));
    cblas_sgemv(CblasRowMajor, CblasNoTrans, 4 * H, H, 1.0f, Wx, H, x, 1, 1.0f, scratch_gates, 1);
    cblas_sgemv(CblasRowMajor, CblasNoTrans, 4 * H, H, 1.0f, Wh, H, h_prev, 1, 1.0f, scratch_gates, 1);
#elif defined(_M_X64) && !defined(_M_ARM64EC)
    auto & terms = input_terms[token];
    if (terms.empty()) {
        terms.resize(static_cast<size_t>(4) * H);
        matvec_add(Wx, b, x, 4 * H, H, terms.data());
    }
    for (int i = 0; i < 4 * H; i += 4) {
        float state[4];
        dot4_f32(h_prev, Wh + static_cast<size_t>(i) * H, H, state);
        for (int k = 0; k < 4; ++k) {
            scratch_gates[i + k] = terms[i + k] + state[k];
        }
    }
#else
    for (int i = 0; i < 4 * H; ++i) {
        const float * wx_row = Wx + static_cast<size_t>(i) * H;
        const float * wh_row = Wh + static_cast<size_t>(i) * H;
        scratch_gates[i]     = b[i] + dot_f32(wx_row, x, H) + dot_f32(wh_row, h_prev, H);
    }
#endif

    const float * gi = scratch_gates;
    const float * gf = scratch_gates + H;
    const float * gg = scratch_gates + 2 * H;
    const float * go = scratch_gates + 3 * H;

    for (int j = 0; j < H; ++j) {
        const float i_t   = sigmoidf(gi[j]);
        const float f_t   = sigmoidf(gf[j]);
        const float g_t   = std::tanh(gg[j]);
        const float o_t   = sigmoidf(go[j]);
        const float c_new = f_t * c_prev[j] + i_t * g_t;
        c_out[j]          = c_new;
        h_out[j]          = o_t * std::tanh(c_new);
    }
}

// Score consecutive encoder frames while the predictor state is fixed.
// A blank does not update that state, so the scores stay valid through the
// first non-blank token.
static void joint_argmax_span(const HostDecoderWeights & h,
                              const float *              enc_proj,
                              const float *              pred_proj,
                              int                        n_frames,
                              int                        joint_h,
                              int                        n_classes,
                              std::vector<float> &       join,
                              std::vector<float> &       logits,
                              ScreenScratch &            screen_scratch,
                              std::vector<int> &         out_tokens) {
    join.resize(static_cast<size_t>(n_frames) * joint_h);
    out_tokens.resize(n_frames);
    for (int t = 0; t < n_frames; ++t) {
        const float * enc_row  = enc_proj + static_cast<size_t>(t) * joint_h;
        float *       join_row = join.data() + static_cast<size_t>(t) * joint_h;
        for (int j = 0; j < joint_h; ++j) {
            const float value = enc_row[j] + pred_proj[j];
            join_row[j]       = value > 0.0f ? value : 0.0f;
        }
    }

#if !TRANSCRIBE_HAS_BLAS
    if (screened_argmax(h.joint_screen, h.joint_out_w, h.joint_out_b, join.data(), n_frames, joint_h, screen_scratch,
                        out_tokens.data())) {
        return;
    }
#endif
    logits.resize(static_cast<size_t>(n_frames) * n_classes);

#if TRANSCRIBE_HAS_BLAS
    cblas_sgemm(CblasRowMajor, CblasNoTrans, CblasTrans, n_frames, n_classes, joint_h, 1.0f, join.data(), joint_h,
                h.joint_out_w.data(), joint_h, 0.0f, logits.data(), n_classes);
#else
    // Class-major: each output row is read once per span and dotted with
    // every frame's joint vector while it is in cache, instead of streaming
    // the whole [n_classes, joint_h] matrix once per frame.
    for (int i = 0; i < n_classes; ++i) {
        const float * w = h.joint_out_w.data() + static_cast<size_t>(i) * joint_h;
        int           t = 0;
        for (; t + 4 <= n_frames; t += 4) {
            float out[4];
            dot4_f32(w, join.data() + static_cast<size_t>(t) * joint_h, joint_h, out);
            for (int f = 0; f < 4; ++f) {
                logits[static_cast<size_t>(t + f) * n_classes + i] = out[f];
            }
        }
        for (; t < n_frames; ++t) {
            logits[static_cast<size_t>(t) * n_classes + i] =
                dot_f32(w, join.data() + static_cast<size_t>(t) * joint_h, joint_h);
        }
    }
#endif

    // Add the output bias during argmax instead of writing it to every row.
    for (int t = 0; t < n_frames; ++t) {
        float * row      = logits.data() + static_cast<size_t>(t) * n_classes;
        int     best_idx = 0;
        float   best_val = row[0] + h.joint_out_b[0];
        for (int i = 1; i < n_classes; ++i) {
            const float value = row[i] + h.joint_out_b[i];
            if (value > best_val) {
                best_val = value;
                best_idx = i;
            }
        }
        out_tokens[t] = best_idx;
    }
}

// Run RNN-T greedy decode against the encoder output. `encoded` is a
// host-side buffer laid out [T_enc * d_model] in T-major order (each
// contiguous d_model-sized chunk is one time step's encoder vector) —
// matches the rnnt.encoded reference dump.
//
// Returns the emitted token sequence (excluding blanks) and the
// per-token encoder frame indices.
transcribe_status decode_rnnt_greedy(const HostDecoderWeights & host,
                                     const GigaamHParams &      hp,
                                     const float *              encoded,
                                     int                        T_enc,
                                     int                        max_symbols_per_step,
                                     std::vector<int> &         out_tokens,
                                     std::vector<int> &         out_frames) {
    out_tokens.clear();
    out_frames.clear();

    const int H        = hp.pred_hidden;
    const int enc_d    = hp.enc_d_model;
    const int joint_h  = hp.joint_hidden;
    const int n_class  = hp.joint_n_classes;
    const int blank_id = n_class - 1;

    // Precompute encoder projection for every frame in one BLAS sgemm
    // (or a fallback loop). The joint's enc_w @ f_t + enc_b is independent
    // of decode state, so hoisting it out of the inner loop eliminates
    // O(iters) redundant matvecs and gives BLAS a single large matrix.
    std::vector<float> enc_proj_all(static_cast<size_t>(T_enc) * static_cast<size_t>(joint_h));
#if TRANSCRIBE_HAS_BLAS
    cblas_sgemm(CblasRowMajor, CblasNoTrans, CblasTrans, T_enc, joint_h, enc_d, 1.0f, encoded, enc_d,
                host.joint_enc_w.data(), enc_d, 0.0f, enc_proj_all.data(), joint_h);
#elif defined(_M_X64) && !defined(_M_ARM64EC)
    int t0 = 0;
    for (; t0 <= T_enc - 4; t0 += 4) {
        const float * block = encoded + static_cast<size_t>(t0) * enc_d;
        for (int j = 0; j < joint_h; ++j) {
            float values[4];
            dot4_f32(host.joint_enc_w.data() + static_cast<size_t>(j) * enc_d, block, enc_d, values);
            for (int k = 0; k < 4; ++k) {
                enc_proj_all[static_cast<size_t>(t0 + k) * joint_h + j] = values[k];
            }
        }
    }
    for (int t = t0; t < T_enc; ++t) {
        const float * frame = encoded + static_cast<size_t>(t) * enc_d;
        float *       proj  = enc_proj_all.data() + static_cast<size_t>(t) * joint_h;
        matvec_add(host.joint_enc_w.data(), nullptr, frame, joint_h, enc_d, proj);
    }
#else
    for (int t = 0; t < T_enc; ++t) {
        const float * frame = encoded + static_cast<size_t>(t) * enc_d;
        float *       proj  = enc_proj_all.data() + static_cast<size_t>(t) * joint_h;
        matvec_add(host.joint_enc_w.data(), nullptr, frame, joint_h, enc_d, proj);
    }
#endif
    for (int t = 0; t < T_enc; ++t) {
        float * proj = enc_proj_all.data() + static_cast<size_t>(t) * joint_h;
        for (int j = 0; j < joint_h; ++j) {
            proj[j] += host.joint_enc_b[j];
        }
    }

    std::vector<float> h_cur(H, 0.0f);
    std::vector<float> c_cur(H, 0.0f);
    std::vector<float> h_next(H, 0.0f);
    std::vector<float> c_next(H, 0.0f);
    std::vector<float> gates(4 * H, 0.0f);
    std::vector<float> pred_in(H, 0.0f);  // embed lookup output
    std::vector<float> pred_proj(joint_h, 0.0f);
    std::vector<float> span_join;
    std::vector<float> span_logits;
    std::vector<int>   span_tokens;
    ScreenScratch      screen_scratch;
    InputTerms         input_terms;

    // Advance the predictor from the last emitted token and project its output.
    // The projection stays valid until the next token.
    const auto predict = [&](int token) {
        if (token < 0) {
            std::fill(pred_in.begin(), pred_in.end(), 0.0f);
        } else {
            std::memcpy(pred_in.data(), host.pred_embed.data() + static_cast<size_t>(token) * H, H * sizeof(float));
        }
        lstm_step(pred_in.data(), h_cur.data(), c_cur.data(), host.lstm_Wx[0].data(), host.lstm_Wh[0].data(),
                  host.lstm_b[0].data(), H, h_next.data(), c_next.data(), gates.data(), input_terms, token);
        matvec_add(host.joint_pred_w.data(), host.joint_pred_b.data(), h_next.data(), joint_h, H, pred_proj.data());
    };

    bool fresh = true;  // first step uses zero input + zero state (reference predict(None, None))

    // Predictor-dirty cache: on a blank emission `(prev_token, h_cur, c_cur)`
    // are unchanged, so the next LSTM step would deterministically produce
    // the same `h_next`. Skip the unroll and reuse `h_next`; recompute on
    // emit (where state and last_token change). Bit-exact with the
    // unconditional path.
    bool predictor_dirty = true;

    // Speculate over a short span. Consume all leading blank frames, but stop
    // at the first token because it changes the predictor state. Frames past
    // the first token are scored for nothing. Full scoring gains from sharing
    // each class row between frames, so its span doubles over blank runs.
    // Screening makes a frame so cheap that short spans waste the least work.
    const bool screened      = !host.joint_screen.scale.empty();
    const int  lookahead_min = screened ? 2 : 8;
    const int  lookahead_max = screened ? 2 : 32;
    int        lookahead     = lookahead_min;
    int        t             = 0;
    int        sym_count     = 0;  // tokens already emitted at frame t
    while (t < T_enc) {
        if (predictor_dirty) {
            predict(fresh ? -1 : out_tokens.back());
            predictor_dirty = false;
        }

        const int span = std::min(lookahead, T_enc - t);
        joint_argmax_span(host, enc_proj_all.data() + static_cast<size_t>(t) * joint_h, pred_proj.data(), span, joint_h, n_class,
                          span_join, span_logits, screen_scratch, span_tokens);

        int offset = 0;
        while (offset < span && span_tokens[offset] == blank_id) {
            ++offset;
        }
        if (offset == span) {
            t += span;
            sym_count = 0;
            lookahead = std::min(2 * lookahead, lookahead_max);
            continue;
        }
        lookahead = lookahead_min;

        // Commit the first token and candidate predictor state at its frame.
        t += offset;
        out_tokens.push_back(span_tokens[offset]);
        out_frames.push_back(t);
        h_cur           = h_next;
        c_cur           = c_next;
        fresh           = false;
        predictor_dirty = true;

        // A frame may emit more than one token, so the next span starts on this
        // frame again unless max_symbols_per_step advances time.
        sym_count = offset == 0 ? sym_count + 1 : 1;
        if (max_symbols_per_step > 0 && sym_count >= max_symbols_per_step) {
            ++t;
            sym_count = 0;
        }
    }

    return TRANSCRIBE_OK;
}

// CTC greedy decode. The 1×1 Conv1d head is a per-frame linear:
//   logits[t, :] = ctc_w @ encoded[t, :] + ctc_b
// Layout of host.ctc_w after readback: ggml ne=[1, d_model, n_classes]
// is byte-equivalent to a row-major [n_classes, d_model] matrix (the
// k=1 axis collapses), which is what matvec_add expects.
transcribe_status decode_ctc_greedy(const HostDecoderWeights & host,
                                    const GigaamHParams &      hp,
                                    const float *              encoded,
                                    int                        T_enc,
                                    std::vector<int> &         out_tokens,
                                    std::vector<int> &         out_frames) {
    out_tokens.clear();
    out_frames.clear();

    const int d_model   = hp.enc_d_model;
    const int n_classes = hp.head_n_classes;
    const int blank_id  = n_classes - 1;

    if (encoded == nullptr || T_enc <= 0 || d_model <= 0 || n_classes <= 0) {
        return TRANSCRIBE_ERR_INVALID_ARG;
    }
    if (static_cast<int>(host.ctc_w.size()) != n_classes * d_model ||
        static_cast<int>(host.ctc_b.size()) != n_classes) {
        log_msg(TRANSCRIBE_LOG_LEVEL_ERROR,
                "gigaam decoder (ctc): host head shape mismatch "
                "(ctc_w=%zu expected=%d, ctc_b=%zu expected=%d)",
                host.ctc_w.size(), n_classes * d_model, host.ctc_b.size(), n_classes);
        return TRANSCRIBE_ERR_INVALID_ARG;
    }

    // logits[T_enc, n_classes] row-major.
    std::vector<float> logits(static_cast<size_t>(T_enc) * static_cast<size_t>(n_classes), 0.0f);
    for (int t = 0; t < T_enc; ++t) {
        const float * frame = encoded + static_cast<size_t>(t) * d_model;
        float *       row   = logits.data() + static_cast<size_t>(t) * n_classes;
        matvec_add(host.ctc_w.data(), host.ctc_b.data(), frame, n_classes, d_model, row);
    }

    // Raw logits before log_softmax, [T_enc, n_classes] row-major.
    if (transcribe::debug::enabled()) {
        const long long shape[2] = { T_enc, n_classes };
        transcribe::debug::dump_host_f32("ctc.logits.raw", logits.data(), static_cast<long long>(logits.size()), shape,
                                         2, "decoder.ctc.logits_raw");
    }

    // Per-frame log_softmax in place.
    for (int t = 0; t < T_enc; ++t) {
        float * row   = logits.data() + static_cast<size_t>(t) * n_classes;
        float   max_v = row[0];
        for (int c = 1; c < n_classes; ++c) {
            if (row[c] > max_v) {
                max_v = row[c];
            }
        }
        double sum = 0.0;
        for (int c = 0; c < n_classes; ++c) {
            sum += std::exp(static_cast<double>(row[c] - max_v));
        }
        const float log_sum = static_cast<float>(std::log(sum)) + max_v;
        for (int c = 0; c < n_classes; ++c) {
            row[c] -= log_sum;
        }
    }

    if (transcribe::debug::enabled()) {
        const long long shape[2] = { T_enc, n_classes };
        transcribe::debug::dump_host_f32("ctc.log_probs", logits.data(), static_cast<long long>(logits.size()), shape,
                                         2, "decoder.ctc.log_probs");
    }

    // Greedy collapse: drop runs of the same label, then drop blanks.
    int prev_label = -1;
    for (int t = 0; t < T_enc; ++t) {
        const float * row    = logits.data() + static_cast<size_t>(t) * n_classes;
        int           best   = 0;
        float         best_v = row[0];
        for (int c = 1; c < n_classes; ++c) {
            if (row[c] > best_v) {
                best_v = row[c];
                best   = c;
            }
        }
        if (best == prev_label) {
            continue;  // run-length collapse
        }
        prev_label = best;
        if (best == blank_id) {
            continue;
        }
        out_tokens.push_back(best);
        out_frames.push_back(t);
    }

    return TRANSCRIBE_OK;
}

}  // namespace transcribe::gigaam
