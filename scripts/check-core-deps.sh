#!/usr/bin/env bash
# 核心层依赖隔离检查（C-02、C-50、C-56、C-68）。
#
# 七条硬约束：
#   1. 核心 crate 的依赖树里不得出现 cpui / cpui-render（C-50）
#   2. 核心 crate 与 dnx-app 的依赖树里不得出现常见网络库 / TLS 库（C-02）
#   3. dnx-core 必须零外部依赖（契约层是纯数据）
#   4. [workspace.dependencies] 中的外部依赖必须用 `=` 精确锁版本（C-68）
#   5. dnx-vcs 必须零内部依赖（版本库独立于契约层与文档管线，见总架构 §2）
#   6. dnx-app 源码中 ui/ 之外的编排层不得导入或引用 cpui / cpui_render（C-56）
#
# 用法：bash scripts/check-core-deps.sh
set -euo pipefail

tree=$(cargo tree -e normal -p dnx-core -p dnx-font -p dnx-doc -p dnx-docx -p dnx-vcs)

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

# dnx-vcs 不依赖任何内部 crate：版本库是可单独替换的模块，不随契约层或文档管线一起变。
vcs_tree=$(cargo tree -e normal -p dnx-vcs)
if grep -E '\bdnx-(core|font|doc|docx|cli|app)\b' <<<"$vcs_tree"; then
  echo "失败：dnx-vcs 不得依赖内部 crate，实际依赖树：" >&2
  cargo tree -e normal -p dnx-vcs >&2
  exit 1
fi

# C-68：[workspace.dependencies] 的每个外部依赖都必须写 `=版本`。
# 内部 crate 用 `path = ...`（无 version）时跳过；写了 version 的才检查。
manifest="Cargo.toml"
if [ ! -f "$manifest" ]; then
  echo "失败：找不到 $manifest，无法检查 C-68 精确版本锁" >&2
  exit 1
fi

awk '
  /^[[:space:]]*\[/ {
    in_deps = ($0 ~ /^[[:space:]]*\[workspace\.dependencies\][[:space:]]*$/)
    next
  }
  !in_deps || /^[[:space:]]*#/ || /^[[:space:]]*$/ { next }
  {
    line = $0
    key = line
    sub(/[[:space:]]*=.*/, "", key)
    gsub(/^[[:space:]]+|[[:space:]]+$/, "", key)

    # 内部 crate：带 path = "..."
    if (line ~ /path[[:space:]]*=/) { next }

    # 普通字符串写法：name = "=x.y.z"
    if (line ~ /=[[:space:]]*"[^"]*"/) {
      match(line, /=[[:space:]]*"[^"]*"/)
      value = substr(line, RSTART, RLENGTH)
      sub(/^=[[:space:]]*"/, "", value)
      sub(/"$/, "", value)
      if (value !~ /^=/) {
        printf "失败：%s 的依赖 %s 未精确锁版本（应为 =版本，实际 \"%s\"）（C-68）\n", FILENAME, key, value > "/dev/stderr"
        bad = 1
      }
      next
    }

    # inline table 写法：name = { version = "=x.y.z", ... }
    if (line ~ /version[[:space:]]*=/) {
      match(line, /version[[:space:]]*=[[:space:]]*"[^"]*"/)
      value = substr(line, RSTART, RLENGTH)
      sub(/^version[[:space:]]*=[[:space:]]*"/, "", value)
      sub(/"$/, "", value)
      if (value !~ /^=/) {
        printf "失败：%s 的依赖 %s 未精确锁版本（应为 =版本，实际 \"%s\"）（C-68）\n", FILENAME, key, value > "/dev/stderr"
        bad = 1
      }
      next
    }

    printf "失败：%s 的依赖 %s 无法解析版本，请手工确认（C-68）\n", FILENAME, key > "/dev/stderr"
    bad = 1
  }
  END { exit bad }
' "$manifest" || exit 1

# C-02 对整个应用成立：dnx-app（含 cpui）同样不得引入网络 / TLS 库。
app_tree=$(cargo tree -e normal -p dnx-app)
if grep -iE '\b(reqwest|hyper|ureq|tokio|curl|native-tls|rustls|openssl|h2|mio)\b' <<<"$app_tree"; then
  echo "失败：dnx-app 依赖树出现网络/异步运行时库（C-02）：" >&2
  cargo tree -e normal -p dnx-app >&2
  exit 1
fi

# C-56：编排层（crates/dnx-app/src 下 ui/ 之外的 .rs）不得导入或引用 cpui。
# 跳过纯注释行（//、///、//! 以及块注释内以 * 开头的行）。
if [ -d crates/dnx-app/src ]; then
  while IFS= read -r src_file; do
    if grep -vE '^[[:space:]]*(//|/\*|\*)' "$src_file" | grep -nE 'use[[:space:]]+cpui(_render)?\b|\bcpui(_render)?::'; then
      echo "失败：编排层文件 $src_file 导入了 cpui（C-56 要求只在 src/ui/ 内使用 cpui）" >&2
      exit 1
    fi
  done < <(find crates/dnx-app/src -path 'crates/dnx-app/src/ui' -prune -o -name '*.rs' -print)
fi

echo "OK：核心依赖树无 cpui 与网络库，dnx-app 无网络库；dnx-core 零依赖；dnx-vcs 零内部依赖；编排层未导入 cpui；workspace 依赖均已精确锁版本"
