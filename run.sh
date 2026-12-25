#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

MODE="${1:-help}"
PORT="${PORT:-3000}"
LLM_PORT="${LLM_PORT:-18080}"
MODEL="models/LFM3-1.7B-MIX-Q4_K_M.gguf"

# Prefer CUDA 12.8 on GTX 1080 Ti (2.84x faster prefill & faster decode than Vulkan)
if [ -x "./tools/llama-cuda/llama-server" ]; then
  LLAMA_BIN="./tools/llama-cuda/llama-server"
  LLAMA_LIB="./tools/llama-cuda"
  BACKEND="CUDA 12.8"
else
  LLAMA_BIN="./tools/llama/llama-server"
  LLAMA_LIB="./tools/llama"
  BACKEND="Vulkan"
fi

ensure_llama() {
  if ! curl -sf "http://127.0.0.1:${LLM_PORT}/health" >/dev/null 2>&1; then
    echo "[run.sh] Starting LFM3-1.7B (${BACKEND}) on 127.0.0.1:${LLM_PORT} (-np 10 -c 16384 -ngl 99)..."
    pkill -f "llama-server.*${LLM_PORT}" 2>/dev/null || true
    sleep 0.5
    LD_LIBRARY_PATH="${LLAMA_LIB}:${LD_LIBRARY_PATH:-}" \
      setsid "${LLAMA_BIN}" \
        -m "${MODEL}" \
        --host 127.0.0.1 --port "${LLM_PORT}" \
        -ngl 99 -np 10 -c 16384 --flash-attn off \
        > /tmp/cna-llama.log 2>&1 < /dev/null &
    for i in $(seq 1 60); do
      if curl -sf "http://127.0.0.1:${LLM_PORT}/health" >/dev/null 2>&1; then
        break
      fi
      sleep 0.5
    done
    # 1-token warmup
    curl -sf "http://127.0.0.1:${LLM_PORT}/v1/chat/completions" \
      -H "Content-Type: application/json" \
      -d '{"model":"LFM3-1.7B-MIX-Q4_K_M","messages":[{"role":"user","content":"hi"}],"max_tokens":1,"reasoning_format":"none","chat_template_kwargs":{"enable_thinking":false}}' \
      >/dev/null 2>&1 || true
    echo "[run.sh] LFM3-1.7B (${BACKEND}) ready & warmed up!"
  fi
}

case "$MODE" in
  run)
    TURNS="${2:-111}"
    RUN_NAME="${3:-campaign-$(date +%Y%m%d-%H%M%S)}"
    ensure_llama
    exec ./target/release/cna-sim run \
      --scenario campaign-game \
      --turns "${TURNS}" \
      --llm-url "http://127.0.0.1:${LLM_PORT}" \
      --out "runs/${RUN_NAME}"
    ;;
  run-fast)
    TURNS="${2:-111}"
    RUN_NAME="${3:-fast-${TURNS}t-$(date +%Y%m%d-%H%M%S)}"
    exec ./target/release/cna-sim run \
      --scenario campaign-game \
      --turns "${TURNS}" \
      --heuristic-only \
      --out "runs/${RUN_NAME}"
    ;;
  replay)
    pkill -f "cna-sim replay" 2>/dev/null || true
    exec ./target/release/cna-sim replay --runs-dir runs --port "${PORT}"
    ;;
  *)
    echo "Usage:"
    echo "  ./run.sh run [turns=111] [run_name]   # Headless max-speed 10-LLM 1:1 campaign -> runs/<run_name>"
    echo "  ./run.sh run-fast [turns=111] [name]  # Headless pure-Rust 1:1 campaign (<1s for 111 turns!)"
    echo "  ./run.sh replay                       # Open Video Replay Studio at http://127.0.0.1:3000"
    ;;
esac
