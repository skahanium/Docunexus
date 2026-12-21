#!/usr/bin/env bash
# 核心层零 UI 依赖检查（C-50、C-56）。
#
# 两条硬约束：
#   1. 核心 crate 的依赖树里不得出现 cpui / cpui-render
#   2. dnx-core 必须零依赖（契约层是纯数据）
#
# 用法：bash scripts/check-core-deps.sh
set -euo pipefail

tree=$(cargo tree -p dnx-core -p dnx-font -p dnx-doc -p dnx-layout -p dnx-docx)

if grep -i cpui <<<"$tree"; then
  echo "失败：核心 crate 依赖树出现 cpui（C-50）" >&2
  exit 1
fi

core_lines=$(cargo tree -p dnx-core | wc -l)
if [ "$core_lines" -ne 1 ]; then
  echo "失败：dnx-core 应零依赖，实际依赖树：" >&2
  cargo tree -p dnx-core >&2
  exit 1
fi

echo "OK：核心依赖树无 cpui；dnx-core 零依赖"
