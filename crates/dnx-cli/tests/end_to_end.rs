//! 端到端集成测试：真的跑 `dnx-cli` 可执行文件。
//!
//! 覆盖 S1.11 的验收口径：成功导出与字节可复现、**error 级诊断不产生文件**、非法模板
//! 拒绝导出、模板覆盖成无汉字字体拒绝导出（D-16）、字体配置坏路径时一次报全、用法错误
//! 退出码 2、原子写失败不留临时文件。
//!
//! 字体按能力动态挑（`common`），不依赖本机装了 GB/T 那套。

mod common;

use common::{exit_code, fixtures, run, sample, samples_dir, stderr, stdout, Workspace};

fn export_args(
    markdown: &str,
    project: &str,
    meta: &str,
    fonts: &std::path::Path,
    out: &std::path::Path,
) -> Vec<String> {
    vec![
        "export-docx".to_string(),
        markdown.to_string(),
        "--project".to_string(),
        project.to_string(),
        "--meta".to_string(),
        meta.to_string(),
        "--fonts".to_string(),
        fonts.display().to_string(),
        "-o".to_string(),
        out.display().to_string(),
    ]
}

fn run_export(args: &[String]) -> std::process::Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&refs)
}

#[test]
fn a_clean_sample_exports_reproducible_bytes_with_eight_parts() {
    let workspace = Workspace::new("happy");
    let fonts = workspace.fonts_toml();
    let first = workspace.path("notice.docx");
    let second = workspace.path("notice-again.docx");

    let args = export_args(
        &sample("notice.md"),
        &sample("project.toml"),
        &sample("notice.toml"),
        &fonts,
        &first,
    );
    let output = run_export(&args);
    assert_eq!(
        exit_code(&output),
        0,
        "stdout={}\nstderr={}",
        stdout(&output),
        stderr(&output)
    );
    assert!(first.exists(), "应写出 docx");
    assert!(stdout(&output).contains("已写出"), "{}", stdout(&output));

    let mut again = args.clone();
    let index = again.len() - 1;
    again[index] = second.display().to_string();
    let output = run_export(&again);
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));

    let bytes = std::fs::read(&first).unwrap();
    assert_eq!(bytes, std::fs::read(&second).unwrap(), "同一输入字节相同");

    let parts = dnx_docx::zip::read_zip(&bytes).expect("应能读回");
    assert_eq!(parts.len(), 8, "最小部件集 8 个");
    assert!(
        parts.iter().all(|part| part.name != "word/numbering.xml"),
        "列表不建 numbering.xml"
    );
    // C-62：写进 docx 的是**注册显示名**（`FontSet::families()` 挑的那条）
    let document = parts
        .iter()
        .find(|part| part.name == "word/document.xml")
        .map(|part| String::from_utf8_lossy(&part.data).into_owned())
        .expect("应有 document.xml");
    assert!(
        document.contains(&format!("w:eastAsia=\"{}\"", fixtures().cjk_name)),
        "写进 docx 的应是注册显示名 {}",
        fixtures().cjk_name
    );
    assert!(
        workspace.leftover_temporaries().is_empty(),
        "原子写不留临时文件"
    );
}

#[test]
fn validate_reports_a_clean_sample() {
    let workspace = Workspace::new("validate");
    let fonts = workspace.fonts_toml();
    let output = run(&[
        "validate",
        &sample("notice.md"),
        "--project",
        &sample("project.toml"),
        "--meta",
        &sample("notice.toml"),
        "--fonts",
        &fonts.display().to_string(),
    ]);
    assert_eq!(
        exit_code(&output),
        0,
        "stdout={}\nstderr={}",
        stdout(&output),
        stderr(&output)
    );
    assert!(stdout(&output).contains("校验通过"), "{}", stdout(&output));
}

#[test]
fn a_missing_signature_only_warns_and_still_exports() {
    // C-17：落款缺失给 Warning，**不阻断导出**，也不静默省略。
    let workspace = Workspace::new("warning");
    let fonts = workspace.fonts_toml();
    let project = workspace.write("project.toml", "name = \"测试项目\"\n");
    let meta = workspace.write(
        "属性.toml",
        "doc-id = \"warn-001\"\ntitle = \"关于测试的通知\"\n",
    );
    let out = workspace.path("warn.docx");

    let args = export_args(
        &sample("notice.md"),
        &project.display().to_string(),
        &meta.display().to_string(),
        &fonts,
        &out,
    );
    let output = run_export(&args);
    assert_eq!(
        exit_code(&output),
        0,
        "Warning 不阻断导出：stdout={}\nstderr={}",
        stdout(&output),
        stderr(&output)
    );
    assert!(stdout(&output).contains("警告"), "{}", stdout(&output));
    assert!(out.exists());
}

#[test]
fn error_level_diagnostics_block_the_export_and_write_nothing() {
    let workspace = Workspace::new("errors");
    let fonts = workspace.fonts_toml();

    let cases: [(&str, &str, &str); 4] = [
        ("notice-跳级.md", "notice-跳级.toml", "直接跳到"),
        ("notice-手写编号.md", "notice-手写编号.toml", "双重编号"),
        ("notice-缺字.md", "notice-缺字.toml", "缺字"),
        ("notice-full.md", "notice.toml", "尚未支持输出"),
    ];

    for (markdown, meta, expected) in cases {
        let out = workspace.path(&format!("{markdown}.docx"));
        let args = export_args(
            &sample(markdown),
            &sample("project.toml"),
            &sample(meta),
            &fonts,
            &out,
        );
        let output = run_export(&args);
        assert_eq!(
            exit_code(&output),
            1,
            "{markdown} 应失败：stdout={}\nstderr={}",
            stdout(&output),
            stderr(&output)
        );
        assert!(
            stdout(&output).contains(expected),
            "{markdown} 应报「{expected}」：{}",
            stdout(&output)
        );
        assert!(!out.exists(), "{markdown} 失败时不得产生文件");
    }
}

#[test]
fn illegal_templates_are_refused_without_writing_a_file() {
    let workspace = Workspace::new("templates");
    let fonts = workspace.fonts_toml();
    let template_dir = samples_dir().join("templates");

    for name in [
        "非法-行距越界",
        "非法-边距和越界",
        "非法-白名单外键",
        "非法-字体未安装",
    ] {
        let out = workspace.path(&format!("{name}.docx"));
        let mut args = export_args(
            &sample("notice.md"),
            &sample("project.toml"),
            &sample("notice.toml"),
            &fonts,
            &out,
        );
        args.push("--template".to_string());
        args.push(name.to_string());
        args.push("--template-dir".to_string());
        args.push(template_dir.display().to_string());

        let output = run_export(&args);
        assert_eq!(
            exit_code(&output),
            1,
            "{name} 应被拒绝：stdout={}\nstderr={}",
            stdout(&output),
            stderr(&output)
        );
        assert!(
            stdout(&output).contains("模板校验未通过"),
            "{name} 应报模板错误：{}",
            stdout(&output)
        );
        assert!(!out.exists(), "{name} 不得产生文件");
    }
}

#[test]
fn a_template_font_without_chinese_is_refused() {
    // D-16 关闭用例：模板把正文换成已安装但无汉字的字体 → 缺字 → 拒绝导出、不产生文件。
    let workspace = Workspace::new("non-cjk");
    let fonts = workspace.fonts_toml();
    let template = workspace.write(
        "templates/无汉字.toml",
        &format!("[fonts]\nfang_song = \"{}\"\n", fixtures().non_cjk_name),
    );
    let template_dir = template.parent().unwrap().display().to_string();
    let out = workspace.path("non-cjk.docx");

    let mut args = export_args(
        &sample("notice.md"),
        &sample("project.toml"),
        &sample("notice.toml"),
        &fonts,
        &out,
    );
    args.push("--template".to_string());
    args.push("无汉字".to_string());
    args.push("--template-dir".to_string());
    args.push(template_dir);

    let output = run_export(&args);
    assert_eq!(
        exit_code(&output),
        1,
        "stdout={}\nstderr={}",
        stdout(&output),
        stderr(&output)
    );
    assert!(stdout(&output).contains("缺字"), "{}", stdout(&output));
    assert!(!out.exists(), "拒绝导出时不得产生文件");
}

#[test]
fn a_broken_font_path_still_reports_the_other_problems() {
    // 一次报全：字体文件坏掉不妨碍把正文的问题一起报出来。
    let workspace = Workspace::new("bad-font");
    let fonts = workspace.write(
        "fonts.toml",
        "[fonts]\nxiao_biao_song = \"C:/不存在/小标宋.ttf\"\nfang_song = \"C:/不存在/仿宋.ttf\"\nhei_ti = \"C:/不存在/黑体.ttf\"\nkai_ti = \"C:/不存在/楷体.ttf\"\nsong_ti = \"C:/不存在/宋体.ttc\"\n",
    );
    let out = workspace.path("bad-font.docx");

    let args = export_args(
        &sample("notice-跳级.md"),
        &sample("project.toml"),
        &sample("notice-跳级.toml"),
        &fonts,
        &out,
    );
    let output = run_export(&args);
    assert_eq!(exit_code(&output), 1);
    let printed = stdout(&output);
    assert!(printed.contains("不存在"), "应报坏字体文件：{printed}");
    assert!(printed.contains("直接跳到"), "应同时报正文跳级：{printed}");
    assert!(!out.exists());
}

#[test]
fn usage_errors_exit_with_two() {
    let workspace = Workspace::new("usage");
    let fonts = workspace.fonts_toml();
    let out = workspace.path("usage.docx");

    // 未知参数
    let mut args = export_args(
        &sample("notice.md"),
        &sample("project.toml"),
        &sample("notice.toml"),
        &fonts,
        &out,
    );
    args.push("--bogus".to_string());
    args.push("x".to_string());
    assert_eq!(exit_code(&run_export(&args)), 2);

    // 缺必填的 --fonts
    let output = run(&[
        "export-docx",
        &sample("notice.md"),
        "--project",
        &sample("project.toml"),
        "--meta",
        &sample("notice.toml"),
        "-o",
        &out.display().to_string(),
    ]);
    assert_eq!(exit_code(&output), 2, "{}", stderr(&output));

    // 模板名越界（路径安全由调用方负责）
    let mut args = export_args(
        &sample("notice.md"),
        &sample("project.toml"),
        &sample("notice.toml"),
        &fonts,
        &out,
    );
    args.push("--template".to_string());
    args.push("../x".to_string());
    assert_eq!(exit_code(&run_export(&args)), 2);

    // 未知子命令
    assert_eq!(exit_code(&run(&["frobnicate"])), 2);
}

#[test]
fn a_missing_output_directory_fails_without_leaving_a_temporary() {
    let workspace = Workspace::new("atomic");
    let fonts = workspace.fonts_toml();
    let out = workspace.path("缺失目录").join("out.docx");

    let args = export_args(
        &sample("notice.md"),
        &sample("project.toml"),
        &sample("notice.toml"),
        &fonts,
        &out,
    );
    let output = run_export(&args);
    assert_eq!(exit_code(&output), 1, "{}", stderr(&output));
    assert!(!out.exists());
    assert!(
        workspace.leftover_temporaries().is_empty(),
        "原子写失败不留临时文件"
    );
    assert!(!out.parent().unwrap().exists(), "不创建不存在的目录");
}

#[test]
fn template_check_passes_a_legal_template_and_fails_an_illegal_one() {
    let workspace = Workspace::new("template-check");
    let template_dir = samples_dir().join("templates").display().to_string();

    let output = run(&[
        "template-check",
        "内部稿",
        "--template-dir",
        &template_dir,
    ]);
    assert_eq!(
        exit_code(&output),
        0,
        "stdout={}\nstderr={}",
        stdout(&output),
        stderr(&output)
    );
    assert!(stdout(&output).contains("通过校验"), "{}", stdout(&output));

    let output = run(&[
        "template-check",
        "非法-行距越界",
        "--template-dir",
        &template_dir,
    ]);
    assert_eq!(exit_code(&output), 1);
    assert!(
        stdout(&output).contains("模板校验未通过"),
        "{}",
        stdout(&output)
    );

    // 保留名与越界名字都由调用方拦下
    let output = run(&["template-check", "标准公文", "--template-dir", &template_dir]);
    assert_eq!(exit_code(&output), 1, "{}", stdout(&output));

    let output = run(&["template-check", "a/b", "--template-dir", &template_dir]);
    assert_eq!(exit_code(&output), 2, "{}", stderr(&output));

    let _ = workspace;
}
