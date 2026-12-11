#include <llama.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CKK_MAX_BEAMS 8
#define CKK_MAX_GEN_TOKENS 128
#define CKK_MAX_PROMPT_TOKENS 512
#define CKK_MAX_CAND_BYTES 512
#define CKK_SEQ_CACHE 0

static void ckk_silent_log(enum ggml_log_level level, const char *text, void *user_data) {
    (void)level;
    (void)text;
    (void)user_data;
}

typedef struct {
    struct llama_model *model;
    struct llama_context *ctx;
    const struct llama_vocab *vocab;
    int32_t vocab_size;
    llama_token cached_tokens[CKK_MAX_PROMPT_TOKENS];
    int32_t cached_len;
} CkkLlamaHandle;

void ckk_llama_init_backend(void) {
    llama_log_set(ckk_silent_log, NULL);
    llama_backend_init();
}

CkkLlamaHandle *ckk_llama_load(const char *model_path, uint32_t n_ctx, int32_t n_threads) {
    if (!model_path || !model_path[0]) {
        return NULL;
    }

    struct llama_model_params mparams = llama_model_default_params();
    mparams.n_gpu_layers = 0;

    struct llama_model *model = llama_model_load_from_file(model_path, mparams);
    if (!model) {
        // zenz-v3.2 GGUF models use tokenizer.ggml.pre = "gpt2-small-japanese-char",
        // which upstream llama.cpp rejects unless overridden to "default".
        struct llama_model_kv_override overrides[2];
        memset(overrides, 0, sizeof(overrides));
        overrides[0].tag = LLAMA_KV_OVERRIDE_TYPE_STR;
        strncpy(overrides[0].key, "tokenizer.ggml.pre", sizeof(overrides[0].key) - 1);
        strncpy(overrides[0].val_str, "default", sizeof(overrides[0].val_str) - 1);
        mparams.kv_overrides = overrides;
        model = llama_model_load_from_file(model_path, mparams);
    }
    if (!model) {
        return NULL;
    }

    struct llama_context_params cparams = llama_context_default_params();
    uint32_t effective_ctx = n_ctx < 512 ? 512 : n_ctx;
    // Provide ample unified KV cache capacity for beam search sequences.
    cparams.n_ctx = effective_ctx * 4;
    cparams.n_batch = effective_ctx;
    cparams.n_ubatch = effective_ctx;
    cparams.n_seq_max = (uint32_t)(CKK_MAX_BEAMS * 2 + 2);
    cparams.n_threads = n_threads > 0 ? n_threads : 4;
    cparams.n_threads_batch = cparams.n_threads;
    cparams.kv_unified = true;
    cparams.no_perf = true;

    struct llama_context *ctx = llama_init_from_model(model, cparams);
    if (!ctx) {
        llama_model_free(model);
        return NULL;
    }

    CkkLlamaHandle *h = (CkkLlamaHandle *)calloc(1, sizeof(CkkLlamaHandle));
    if (!h) {
        llama_free(ctx);
        llama_model_free(model);
        return NULL;
    }

    h->model = model;
    h->ctx = ctx;
    h->vocab = llama_model_get_vocab(model);
    h->vocab_size = llama_vocab_n_tokens(h->vocab);
    h->cached_len = 0;
    return h;
}

void ckk_llama_free(CkkLlamaHandle *h) {
    if (!h) return;
    if (h->ctx) llama_free(h->ctx);
    if (h->model) llama_model_free(h->model);
    free(h);
}

// Returns byte offset of the first newline or Zenz PUA marker (\uEE00..\uEE0F), or -1 if none.
int ckk_find_stop_byte_offset(const char *buf, int len) {
    for (int i = 0; i < len; ++i) {
        if (buf[i] == '\n' || buf[i] == '\r') {
            return i;
        }
        if (i + 2 < len &&
            (unsigned char)buf[i] == 0xEE &&
            (unsigned char)buf[i + 1] == 0xB8 &&
            (unsigned char)buf[i + 2] >= 0x80 &&
            (unsigned char)buf[i + 2] <= 0x8F) {
            return i;
        }
    }
    return -1;
}

// Checks stop across the tail of prefix + next_tok because Zenz PUA markers split into 3 byte tokens.
static bool sequence_stops_with(
    CkkLlamaHandle *h,
    const llama_token *prefix,
    int prefix_len,
    llama_token next_tok
) {
    if (llama_vocab_is_eog(h->vocab, next_tok)) {
        return true;
    }
    char tail[256];
    int pos = 0;
    int start = prefix_len > 3 ? prefix_len - 3 : 0;
    for (int i = start; i < prefix_len; ++i) {
        char piece[64];
        int n = llama_token_to_piece(h->vocab, prefix[i], piece, (int)sizeof(piece), 0, false);
        if (n > 0 && pos + n < (int)sizeof(tail)) {
            memcpy(tail + pos, piece, (size_t)n);
            pos += n;
        }
    }
    char piece[64];
    int n = llama_token_to_piece(h->vocab, next_tok, piece, (int)sizeof(piece), 0, false);
    if (n > 0 && pos + n < (int)sizeof(tail)) {
        memcpy(tail + pos, piece, (size_t)n);
        pos += n;
    }
    return ckk_find_stop_byte_offset(tail, pos) >= 0;
}

static int decode_tokens_to_utf8(
    CkkLlamaHandle *h,
    const llama_token *tokens,
    int n_tokens,
    char *out_buf,
    int out_cap
) {
    int pos = 0;
    for (int i = 0; i < n_tokens; ++i) {
        char piece[128];
        int n = llama_token_to_piece(h->vocab, tokens[i], piece, (int)sizeof(piece), 0, false);
        if (n <= 0) continue;
        if (pos + n >= out_cap) break;
        memcpy(out_buf + pos, piece, (size_t)n);
        pos += n;
    }
    int stop = ckk_find_stop_byte_offset(out_buf, pos);
    if (stop >= 0) {
        pos = stop;
    }
    if (out_cap > 0) {
        out_buf[pos] = '\0';
    }
    return pos;
}

// Evaluates prompt into seq 0 reusing KV cache prefix when possible.
// Returns prompt token length on success, or -1 on error.
// After return, logits for the final prompt token are at batch index `last_logit_idx`
// (returned via *out_last_idx).
static int eval_prompt_cached(
    CkkLlamaHandle *h,
    const char *prompt_utf8,
    int prompt_len,
    int32_t *out_last_idx
) {
    llama_token tokens[CKK_MAX_PROMPT_TOKENS];
    int32_t n_tok = llama_tokenize(
        h->vocab,
        prompt_utf8,
        prompt_len,
        tokens,
        CKK_MAX_PROMPT_TOKENS,
        true,
        true
    );
    if (n_tok < 0) {
        // Prompt exceeded CKK_MAX_PROMPT_TOKENS: tokenize full and keep the rightmost tokens
        // so the reading and output marker at the end are preserved.
        int32_t needed = -n_tok;
        llama_token *full = (llama_token *)malloc((size_t)needed * sizeof(llama_token));
        if (!full) {
            return -1;
        }
        int32_t got = llama_tokenize(h->vocab, prompt_utf8, prompt_len, full, needed, true, true);
        if (got <= 0) {
            free(full);
            return -1;
        }
        int32_t keep = got > CKK_MAX_PROMPT_TOKENS ? CKK_MAX_PROMPT_TOKENS : got;
        memcpy(tokens, full + (got - keep), (size_t)keep * sizeof(llama_token));
        free(full);
        n_tok = keep;
    }
    if (n_tok <= 0) {
        return -1;
    }

    llama_memory_t mem = llama_get_memory(h->ctx);

    // Drop any leftover beam sequences (seq >= 1).
    for (llama_seq_id s = 1; s < CKK_MAX_BEAMS * 2 + 2; ++s) {
        llama_memory_seq_rm(mem, s, -1, -1);
    }

    int32_t lcp = 0;
    int32_t min_len = h->cached_len < n_tok ? h->cached_len : n_tok;
    while (lcp < min_len && h->cached_tokens[lcp] == tokens[lcp]) {
        lcp++;
    }
    // Always re-evaluate at least the last prompt token so logits are populated.
    if (lcp == n_tok) {
        lcp = n_tok - 1;
    }

    llama_memory_seq_rm(mem, CKK_SEQ_CACHE, lcp, -1);

    int32_t n_eval = n_tok - lcp;
    struct llama_batch batch = llama_batch_init(n_eval, 0, 1);
    batch.n_tokens = n_eval;
    for (int32_t i = 0; i < n_eval; ++i) {
        batch.token[i] = tokens[lcp + i];
        batch.pos[i] = lcp + i;
        batch.n_seq_id[i] = 1;
        batch.seq_id[i][0] = CKK_SEQ_CACHE;
        batch.logits[i] = (i == n_eval - 1) ? 1 : 0;
    }

    int rc = llama_decode(h->ctx, batch);
    llama_batch_free(batch);
    if (rc != 0) {
        llama_memory_clear(mem, true);
        h->cached_len = 0;
        return -1;
    }

    memcpy(h->cached_tokens, tokens, (size_t)n_tok * sizeof(llama_token));
    h->cached_len = n_tok;
    *out_last_idx = n_eval - 1;
    return n_tok;
}

static void top_k_logprobs(
    const float *logits,
    int32_t vocab_size,
    int k,
    llama_token *out_tokens,
    float *out_logprobs
) {
    float max_val = logits[0];
    for (int32_t i = 1; i < vocab_size; ++i) {
        if (logits[i] > max_val) max_val = logits[i];
    }

    double sum_exp = 0.0;
    for (int32_t i = 0; i < vocab_size; ++i) {
        sum_exp += exp((double)(logits[i] - max_val));
    }
    float log_norm = max_val + (float)log(sum_exp);

    for (int j = 0; j < k; ++j) {
        out_tokens[j] = 0;
        out_logprobs[j] = -1e30f;
    }

    for (int32_t i = 0; i < vocab_size; ++i) {
        float lp = logits[i] - log_norm;
        if (lp > out_logprobs[k - 1]) {
            int pos = k - 1;
            while (pos > 0 && lp > out_logprobs[pos - 1]) {
                out_logprobs[pos] = out_logprobs[pos - 1];
                out_tokens[pos] = out_tokens[pos - 1];
                pos--;
            }
            out_logprobs[pos] = lp;
            out_tokens[pos] = (llama_token)i;
        }
    }
}

int ckk_llama_greedy(
    CkkLlamaHandle *h,
    const char *prompt_utf8,
    int prompt_len,
    int max_tokens,
    char *out_buf,
    int out_cap,
    float *out_score
) {
    if (!h || !prompt_utf8 || !out_buf || out_cap <= 0) {
        return -1;
    }
    if (max_tokens <= 0) max_tokens = 32;
    if (max_tokens > CKK_MAX_GEN_TOKENS) max_tokens = CKK_MAX_GEN_TOKENS;

    int32_t last_idx = 0;
    int32_t n_prompt = eval_prompt_cached(h, prompt_utf8, prompt_len, &last_idx);
    if (n_prompt <= 0) {
        return -1;
    }

    llama_memory_t mem = llama_get_memory(h->ctx);
    // Work on seq 1 copied from prompt cache seq 0 so prompt cache remains pristine!
    const llama_seq_id seq_work = 1;
    llama_memory_seq_cp(mem, CKK_SEQ_CACHE, seq_work, 0, n_prompt);

    llama_token gen[CKK_MAX_GEN_TOKENS];
    int n_gen = 0;
    float total_score = 0.0f;

    const float *logits = llama_get_logits_ith(h->ctx, last_idx);
    if (!logits) {
        llama_memory_seq_rm(mem, seq_work, -1, -1);
        return -1;
    }

    struct llama_batch single = llama_batch_init(1, 0, 1);

    for (int step = 0; step < max_tokens; ++step) {
        llama_token best_tok = 0;
        float best_lp = -1e30f;
        top_k_logprobs(logits, h->vocab_size, 1, &best_tok, &best_lp);

        if (sequence_stops_with(h, gen, n_gen, best_tok)) {
            break;
        }

        gen[n_gen++] = best_tok;
        total_score += best_lp;

        single.n_tokens = 1;
        single.token[0] = best_tok;
        single.pos[0] = n_prompt + step;
        single.n_seq_id[0] = 1;
        single.seq_id[0][0] = seq_work;
        single.logits[0] = 1;

        if (llama_decode(h->ctx, single) != 0) {
            break;
        }
        logits = llama_get_logits_ith(h->ctx, 0);
        if (!logits) break;
    }

    llama_batch_free(single);
    llama_memory_seq_rm(mem, seq_work, -1, -1);

    if (out_score) {
        *out_score = n_gen > 0 ? (total_score / (float)n_gen) : -10.0f;
    }
    return decode_tokens_to_utf8(h, gen, n_gen, out_buf, out_cap);
}

typedef struct {
    llama_token tokens[CKK_MAX_GEN_TOKENS];
    int len;
    float score;
    bool finished;
    llama_seq_id seq_id;
} BeamState;

typedef struct {
    int parent_idx;
    llama_token next_tok;
    float new_score;
    bool finishes;
} BeamExpansion;

static int cmp_expansion_desc(const void *a, const void *b) {
    const BeamExpansion *ea = (const BeamExpansion *)a;
    const BeamExpansion *eb = (const BeamExpansion *)b;
    if (eb->new_score > ea->new_score) return 1;
    if (eb->new_score < ea->new_score) return -1;
    return 0;
}

static int cmp_beam_norm_desc(const void *a, const void *b) {
    const BeamState *ba = (const BeamState *)a;
    const BeamState *bb = (const BeamState *)b;
    float sa = ba->len > 0 ? ba->score / (float)ba->len : -1e9f;
    float sb = bb->len > 0 ? bb->score / (float)bb->len : -1e9f;
    if (sb > sa) return 1;
    if (sb < sa) return -1;
    return 0;
}

int ckk_llama_beam(
    CkkLlamaHandle *h,
    const char *prompt_utf8,
    int prompt_len,
    int beam_width,
    int max_tokens,
    char *out_flat_buf,
    int stride_bytes,
    float *out_scores,
    int max_out_cands
) {
    if (!h || !prompt_utf8 || !out_flat_buf || stride_bytes <= 0 || max_out_cands <= 0) {
        return -1;
    }
    if (beam_width < 1) beam_width = 1;
    if (beam_width > CKK_MAX_BEAMS) beam_width = CKK_MAX_BEAMS;
    if (max_tokens <= 0) max_tokens = 32;
    if (max_tokens > CKK_MAX_GEN_TOKENS) max_tokens = CKK_MAX_GEN_TOKENS;

    int32_t last_idx = 0;
    int32_t n_prompt = eval_prompt_cached(h, prompt_utf8, prompt_len, &last_idx);
    if (n_prompt <= 0) {
        return -1;
    }

    const float *init_logits = llama_get_logits_ith(h->ctx, last_idx);
    if (!init_logits) {
        return -1;
    }

    llama_memory_t mem = llama_get_memory(h->ctx);

    llama_token top_toks[CKK_MAX_BEAMS];
    float top_lps[CKK_MAX_BEAMS];
    top_k_logprobs(init_logits, h->vocab_size, beam_width, top_toks, top_lps);

    BeamState active[CKK_MAX_BEAMS];
    int n_active = 0;
    BeamState finished[CKK_MAX_BEAMS * 2];
    int n_finished = 0;

    int bank = 0; // toggles between bank 0 (seq 1..W) and bank 1 (seq W+1..2W)
    struct llama_batch batch = llama_batch_init(CKK_MAX_BEAMS, 0, 1);

    // Step 0: seed initial beams from prompt logits.
    batch.n_tokens = 0;
    for (int i = 0; i < beam_width; ++i) {
        if (sequence_stops_with(h, NULL, 0, top_toks[i])) {
            continue;
        }
        llama_seq_id sid = (llama_seq_id)(1 + n_active);
        llama_memory_seq_cp(mem, CKK_SEQ_CACHE, sid, 0, n_prompt);

        BeamState *b = &active[n_active];
        b->tokens[0] = top_toks[i];
        b->len = 1;
        b->score = top_lps[i];
        b->finished = false;
        b->seq_id = sid;

        int bi = batch.n_tokens++;
        batch.token[bi] = top_toks[i];
        batch.pos[bi] = n_prompt;
        batch.n_seq_id[bi] = 1;
        batch.seq_id[bi][0] = sid;
        batch.logits[bi] = 1;
        n_active++;
    }

    if (n_active == 0) {
        llama_batch_free(batch);
        return 0;
    }

    if (llama_decode(h->ctx, batch) != 0) {
        llama_batch_free(batch);
        for (llama_seq_id s = 1; s < CKK_MAX_BEAMS * 2 + 2; ++s) {
            llama_memory_seq_rm(mem, s, -1, -1);
        }
        return -1;
    }

    for (int step = 1; step < max_tokens && n_active > 0 && n_finished < beam_width; ++step) {
        BeamExpansion exps[CKK_MAX_BEAMS * CKK_MAX_BEAMS];
        int n_exps = 0;

        for (int b_idx = 0; b_idx < n_active; ++b_idx) {
            const float *logits = llama_get_logits_ith(h->ctx, b_idx);
            if (!logits) continue;
            top_k_logprobs(logits, h->vocab_size, beam_width, top_toks, top_lps);
            for (int k = 0; k < beam_width; ++k) {
                BeamExpansion *e = &exps[n_exps++];
                e->parent_idx = b_idx;
                e->next_tok = top_toks[k];
                e->new_score = active[b_idx].score + top_lps[k];
                e->finishes = sequence_stops_with(h, active[b_idx].tokens, active[b_idx].len, top_toks[k]);
            }
        }

        qsort(exps, (size_t)n_exps, sizeof(BeamExpansion), cmp_expansion_desc);

        int next_bank = 1 - bank;
        llama_seq_id dst_base = (llama_seq_id)(1 + next_bank * CKK_MAX_BEAMS);
        for (int i = 0; i < CKK_MAX_BEAMS; ++i) {
            llama_memory_seq_rm(mem, dst_base + i, -1, -1);
        }

        BeamState next_active[CKK_MAX_BEAMS];
        int n_next = 0;
        batch.n_tokens = 0;

        for (int i = 0; i < n_exps && (n_next < beam_width); ++i) {
            const BeamExpansion *e = &exps[i];
            const BeamState *parent = &active[e->parent_idx];

            if (e->finishes) {
                if (n_finished < CKK_MAX_BEAMS * 2) {
                    BeamState done = *parent;
                    done.score = e->new_score;
                    done.finished = true;
                    finished[n_finished++] = done;
                }
                continue;
            }

            llama_seq_id dst_sid = dst_base + n_next;
            llama_memory_seq_cp(mem, parent->seq_id, dst_sid, 0, n_prompt + parent->len);

            BeamState child = *parent;
            child.tokens[child.len++] = e->next_tok;
            child.score = e->new_score;
            child.seq_id = dst_sid;
            next_active[n_next] = child;

            int bi = batch.n_tokens++;
            batch.token[bi] = e->next_tok;
            batch.pos[bi] = n_prompt + parent->len;
            batch.n_seq_id[bi] = 1;
            batch.seq_id[bi][0] = dst_sid;
            batch.logits[bi] = 1;
            n_next++;
        }

        // Release old bank sequences.
        llama_seq_id old_base = (llama_seq_id)(1 + bank * CKK_MAX_BEAMS);
        for (int i = 0; i < CKK_MAX_BEAMS; ++i) {
            llama_memory_seq_rm(mem, old_base + i, -1, -1);
        }

        memcpy(active, next_active, (size_t)n_next * sizeof(BeamState));
        n_active = n_next;
        bank = next_bank;

        if (n_active == 0) {
            break;
        }
        if (llama_decode(h->ctx, batch) != 0) {
            break;
        }
    }

    // Collect any remaining active beams if not enough finished.
    for (int i = 0; i < n_active && n_finished < CKK_MAX_BEAMS * 2; ++i) {
        finished[n_finished++] = active[i];
    }

    llama_batch_free(batch);
    for (llama_seq_id s = 1; s < CKK_MAX_BEAMS * 2 + 2; ++s) {
        llama_memory_seq_rm(mem, s, -1, -1);
    }

    qsort(finished, (size_t)n_finished, sizeof(BeamState), cmp_beam_norm_desc);

    int out_count = 0;
    for (int i = 0; i < n_finished && out_count < max_out_cands; ++i) {
        char *slot = out_flat_buf + (size_t)out_count * (size_t)stride_bytes;
        int n = decode_tokens_to_utf8(h, finished[i].tokens, finished[i].len, slot, stride_bytes);
        if (n <= 0) continue;

        // Deduplicate identical strings.
        bool dup = false;
        for (int j = 0; j < out_count; ++j) {
            if (strcmp(out_flat_buf + (size_t)j * (size_t)stride_bytes, slot) == 0) {
                dup = true;
                break;
            }
        }
        if (dup) continue;

        if (out_scores) {
            out_scores[out_count] = finished[i].len > 0
                ? (finished[i].score / (float)finished[i].len)
                : -10.0f;
        }
        out_count++;
    }

    return out_count;
}
