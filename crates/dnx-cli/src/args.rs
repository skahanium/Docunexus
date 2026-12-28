//! 手写参数解析。
//!
//! **不引 clap / getopts**：全仓没有参数库，而 `dnx-cli` 是阶段 1~3 的临时验证入口
//! （阶段 4 删除），为一个要删的入口加依赖不值。解析口径只有两条：位置参数按出现
//! 顺序收，`-键 值` / `--键 值` 收进表（键名去掉前导横线后比较，所以 `-o` 与
//! `--o` 是同一个键、`-o` 与 `--out` 不是）；用不上的参数一律报错，不静默忽略。

use std::collections::BTreeMap;

/// 一个子命令的原始参数。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RawArgs {
    positionals: Vec<String>,
    /// 去掉前导横线的键 →（原样拼写, 值）。
    options: BTreeMap<String, (String, String)>,
}

fn bare(name: &str) -> &str {
    name.trim_start_matches('-')
}

impl RawArgs {
    /// 解析 `-键 值` / `--键 值` 与位置参数。
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut raw = RawArgs::default();
        let mut i = 0;
        while i < args.len() {
            let arg = &args[i];
            if !arg.starts_with('-') {
                raw.positionals.push(arg.clone());
                i += 1;
                continue;
            }
            let name = bare(arg);
            if name.is_empty() {
                return Err(format!("`{arg}` 后面没有参数名"));
            }
            let Some(value) = args.get(i + 1) else {
                return Err(format!("{arg} 需要一个值"));
            };
            if raw
                .options
                .insert(name.to_string(), (arg.clone(), value.clone()))
                .is_some()
            {
                return Err(format!("参数 `{name}` 给了两次"));
            }
            i += 2;
        }
        Ok(raw)
    }

    /// 第 `index` 个位置参数（从 0 起）；取走后从表里移除，`finish` 不会把它当多余参数。
    pub fn positional(&mut self, index: usize, what: &str) -> Result<String, String> {
        if index >= self.positionals.len() {
            return Err(format!("缺{what}"));
        }
        Ok(self.positionals.remove(index))
    }

    /// 必填选项（`"-o"` 与 `"--out"` 都按去掉横线的名字查）。
    pub fn required(&mut self, name: &str) -> Result<String, String> {
        self.options
            .remove(bare(name))
            .map(|(_, value)| value)
            .ok_or_else(|| format!("缺 {name}"))
    }

    /// 可选选项。
    pub fn optional(&mut self, name: &str) -> Option<String> {
        self.options.remove(bare(name)).map(|(_, value)| value)
    }

    /// 收尾：还有没用上的选项或位置参数就是写错了。
    pub fn finish(self) -> Result<(), String> {
        let mut problems = Vec::new();
        if !self.options.is_empty() {
            let names: Vec<String> = self
                .options
                .values()
                .map(|(spelling, _)| spelling.clone())
                .collect();
            problems.push(format!("不认识的参数：{}", names.join("、")));
        }
        if !self.positionals.is_empty() {
            problems.push(format!("多余的位置参数：{}", self.positionals.join("、")));
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("；"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn positionals_and_options_are_collected() {
        let mut raw = RawArgs::parse(&args(&[
            "samples/notice.md",
            "--project",
            "p.toml",
            "--meta",
            "m.toml",
            "-o",
            "out.docx",
        ]))
        .unwrap();
        assert_eq!(raw.positional(0, "markdown").unwrap(), "samples/notice.md");
        assert_eq!(raw.required("--project").unwrap(), "p.toml");
        assert_eq!(raw.required("--meta").unwrap(), "m.toml");
        assert_eq!(raw.required("-o").unwrap(), "out.docx");
        assert_eq!(raw.optional("--template"), None);
        raw.finish().unwrap();
    }

    #[test]
    fn a_repeated_option_is_rejected() {
        let err = RawArgs::parse(&args(&["--out", "a", "--out", "b"])).expect_err("重复应报错");
        assert!(err.contains("给了两次"), "{err}");
    }

    #[test]
    fn a_missing_value_is_an_error() {
        let err = RawArgs::parse(&args(&["--out"])).expect_err("缺值应报错");
        assert!(err.contains("--out"), "{err}");
    }

    #[test]
    fn unknown_options_and_extra_positionals_are_rejected() {
        let mut raw = RawArgs::parse(&args(&["a", "b", "--known", "v"])).unwrap();
        assert_eq!(raw.positional(0, "x").unwrap(), "a");
        let err = raw.finish().expect_err("多余参数应报错");
        assert!(err.contains("--known") && err.contains("b"), "{err}");

        let mut raw = RawArgs::parse(&args(&["--known", "v"])).unwrap();
        let err = raw.required("--missing").expect_err("缺必填应报错");
        assert!(err.contains("--missing"), "{err}");
    }

    #[test]
    fn a_bare_dash_is_rejected() {
        let err = RawArgs::parse(&args(&["--"])).expect_err("`--` 应报错");
        assert!(err.contains("没有参数名"), "{err}");
    }
}
