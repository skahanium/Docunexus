#!/usr/bin/env bash
# 核心层依赖隔离检查（C-02、C-50、C-56）。
#
# 三条硬约束：
#   1. 核心 crate 的依赖树里不得出现 cpui / cpui-render（C-50）
#   2. 核心 crate 的依赖树里不得出现常见网络库 / TLS 库（C-02）
#   3. dnx-core 必须零外部依赖（契约层是纯数据）
#
# 用法：bash scripts/check-core-deps.sh
set -euo pipefail

tree=$(cargo tree -e normal -p dnx-core -p dnx-font -p dnx-doc -p dnx-docx)

if grep -iE '\b(cpui|cpui-render)\b' <<<"$tree"; then
  echo "失败：核心 crate 依赖树出现 cpui（C-50）" >&2
  exit 1
fi

if grep -iE '\b(reqwest|hyper|ureq|tokio|curl|native-tls|rustls|openssl|h2|mio)\b' <<<"$tree"; then
  echo "失败：核心 crate 依赖树出现网络/异步运行时库（C-02）" >&2
  exit 1
fi

core_lines=$(cargo tree -e normal -p dnx-core | wc -l)
if [ "$core_lines" -ne 1 ]; then
  echo "失败：dnx-core 应零依赖，实际依赖树：" >&2
  cargo tree -e normal -p dnx-core >&2
  exit 1
fi

echo "OK：核心依赖树无 cpui 与网络库；dnx-core 零依赖"
