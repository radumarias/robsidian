"""Write a GGUF with the exact shape of Qwen2.5-0.5B-Instruct and random weights.

Used only because the model hosts were blocked where the spike ran. Speed depends on
tensor shapes and quant types, not on the values, so tokens per second match the real
model at the same quant type. The answers are noise; the grammar still holds them to JSON.

    python -I shape_model.py <vocab.gguf> <out-f16.gguf>

<vocab.gguf> is llama.cpp's models/ggml-vocab-qwen2.gguf (tokenizer only, no weights).
Then `p0-s3-llama quantize <out-f16.gguf> <out-q4_k_m.gguf> q4_k_m`.
"""

import sys

import gguf
import numpy as np

# Qwen2.5-0.5B-Instruct, from its config.json.
HIDDEN = 896
LAYERS = 24
HEADS = 14
KV_HEADS = 2
FFN = 4864
HEAD_DIM = HIDDEN // HEADS
KV_DIM = KV_HEADS * HEAD_DIM
IM_END = 151645  # <|im_end|>, the end token of the instruct GGUFs


def main(vocab_path: str, out_path: str) -> None:
    vocab = gguf.GGUFReader(vocab_path)
    rng = np.random.default_rng(1)

    def mat(rows: int, cols: int) -> np.ndarray:
        # Stored row-major as [rows, cols]; gguf-py writes the reversed ggml shape.
        return (rng.standard_normal((rows, cols), dtype=np.float32) * 0.02).astype(np.float16)

    def vec(n: int, value: float = 0.0) -> np.ndarray:
        return np.full(n, value, dtype=np.float32)

    w = gguf.GGUFWriter(out_path, "qwen2")
    w.add_name("random weights, Qwen2.5-0.5B-Instruct shape")
    w.add_context_length(32768)
    w.add_embedding_length(HIDDEN)
    w.add_block_count(LAYERS)
    w.add_feed_forward_length(FFN)
    w.add_head_count(HEADS)
    w.add_head_count_kv(KV_HEADS)
    w.add_rope_freq_base(1_000_000.0)
    w.add_layer_norm_rms_eps(1e-6)
    w.add_file_type(gguf.LlamaFileType.MOSTLY_F16)

    tok = vocab.fields
    tokens = [bytes(tok["tokenizer.ggml.tokens"].parts[i]) for i in tok["tokenizer.ggml.tokens"].data]
    types = [int(tok["tokenizer.ggml.token_type"].parts[i][0]) for i in tok["tokenizer.ggml.token_type"].data]
    merges = [bytes(tok["tokenizer.ggml.merges"].parts[i]).decode() for i in tok["tokenizer.ggml.merges"].data]
    w.add_tokenizer_model("gpt2")
    w.add_tokenizer_pre("qwen2")
    w.add_token_list(tokens)
    w.add_token_types(types)
    w.add_token_merges(merges)
    w.add_eos_token_id(IM_END)
    w.add_pad_token_id(151643)
    w.add_bos_token_id(151643)
    w.add_add_bos_token(False)
    n_vocab = len(tokens)

    # Tied embeddings, as in the real model: no output.weight.
    w.add_tensor("token_embd.weight", mat(n_vocab, HIDDEN))
    w.add_tensor("output_norm.weight", vec(HIDDEN, 1.0))
    for i in range(LAYERS):
        p = f"blk.{i}."
        w.add_tensor(p + "attn_norm.weight", vec(HIDDEN, 1.0))
        w.add_tensor(p + "attn_q.weight", mat(HIDDEN, HIDDEN))
        w.add_tensor(p + "attn_q.bias", vec(HIDDEN))
        w.add_tensor(p + "attn_k.weight", mat(KV_DIM, HIDDEN))
        w.add_tensor(p + "attn_k.bias", vec(KV_DIM))
        w.add_tensor(p + "attn_v.weight", mat(KV_DIM, HIDDEN))
        w.add_tensor(p + "attn_v.bias", vec(KV_DIM))
        w.add_tensor(p + "attn_output.weight", mat(HIDDEN, HIDDEN))
        w.add_tensor(p + "ffn_norm.weight", vec(HIDDEN, 1.0))
        w.add_tensor(p + "ffn_gate.weight", mat(FFN, HIDDEN))
        w.add_tensor(p + "ffn_up.weight", mat(FFN, HIDDEN))
        w.add_tensor(p + "ffn_down.weight", mat(HIDDEN, FFN))

    w.write_header_to_file()
    w.write_kv_data_to_file()
    w.write_tensors_to_file()
    w.close()


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
