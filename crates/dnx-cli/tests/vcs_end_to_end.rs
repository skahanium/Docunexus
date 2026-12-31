//! 版本管理端到端集成测试：真的跑 `dnx-cli` 可执行文件（S2.7）。
//!
//! 覆盖测试与验收策略 §2.5 的 11 类场景：初始化与提交、移动目录保留历史、差异、标签与非法标签名、
//! 回滚与工作区隔离、历史版本检出与 C-74 跨阶段闭环（改模板后按当前模板重导历史版本）、
//! 彻底清除历史与共享对象、损坏注入与 fsck / gc、锁冲突与显式解锁、属性备份与恢复（C-65）、
//! `doc-id` 校验口径一致。
//!
//! 字体按能力动态挑（`common`），不依赖本机装了 GB/T 那套。

mod common;

use std::path::{Path, PathBuf};

use common::{Workspace, exit_code, run, sample, samples_dir, stderr, stdout};
use dnx_core::units::{mm_to_twips, round_to_i32};

/// 一个带版本库的临时项目。
struct Project {
    workspace: Workspace,
    root: PathBuf,
}

impl Project {
    /// 建好项目目录与 `project.toml`，并执行 `vcs init`。
    fn new(tag: &str) -> Self {
        let workspace = Workspace::new(tag);
        let root = workspace.path("proj");
        std::fs::create_dir_all(&root).expect("项目目录应能建");
        std::fs::write(
            root.join("project.toml"),
            "name = \"项目\"\ntitle = \"默认标题\"\ndate = \"2026年12月29日\"\n",
        )
        .expect("应能写入");
        let project = Project { workspace, root };
        let output = project.vcs(&["init", "--project-dir", &project.root_str()]);
        assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
        project
    }

    fn root_str(&self) -> String {
        self.root.display().to_string()
    }

    fn doc_dir(&self, doc_id: &str) -> PathBuf {
        self.root.join("docs").join(doc_id)
    }

    /// 写出一份公文：正文、属性（可追加键）与资源。
    fn write_doc(&self, doc_id: &str, body: &str, extra_meta: &str, assets: &[(&str, &[u8])]) {
        let dir = self.doc_dir(doc_id);
        std::fs::create_dir_all(dir.join("资源")).expect("目录应能建");
        std::fs::write(dir.join("正文.md"), body).expect("应能写入");
        // 调用方自己给了 title 时不再写默认标题，免得键重复。
        let title = if extra_meta.contains("title =") {
            ""
        } else {
            "title = \"标题\"\n"
        };
        std::fs::write(
            dir.join("属性.toml"),
            format!("doc-id = \"{doc_id}\"\n{title}{extra_meta}"),
        )
        .expect("应能写入");
        let _ = std::fs::remove_dir_all(dir.join("资源"));
        for (name, bytes) in assets {
            let path = dir.join("资源").join(name);
            std::fs::create_dir_all(path.parent().expect("有父目录")).expect("目录应能建");
            std::fs::write(path, bytes).expect("应能写入");
        }
    }

    /// 写出一份公文并提交，返回提交 ID。
    fn commit_doc(
        &self,
        doc_id: &str,
        body: &str,
        extra_meta: &str,
        assets: &[(&str, &[u8])],
        message: &str,
    ) -> String {
        self.write_doc(doc_id, body, extra_meta, assets);
        let args = [
            "commit".to_string(),
            "--project-dir".to_string(),
            self.root_str(),
            "--doc-id".to_string(),
            doc_id.to_string(),
            "-m".to_string(),
            message.to_string(),
        ];
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = self.vcs(&refs);
        assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
        commit_id(&output)
    }

    /// 在默认目录之外的某个目录上提交。
    fn commit_dir(&self, doc_id: &str, dir: &Path, message: &str) -> String {
        let output = self.vcs(&[
            "commit",
            "--project-dir",
            &self.root_str(),
            "--doc-id",
            doc_id,
            "--doc-dir",
            &dir.display().to_string(),
            "-m",
            message,
        ]);
        assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
        commit_id(&output)
    }

    /// 跑 `dnx-cli vcs <args>`。
    fn vcs(&self, args: &[&str]) -> std::process::Output {
        let mut full: Vec<String> = vec!["vcs".to_string()];
        full.extend(args.iter().map(|s| s.to_string()));
        let refs: Vec<&str> = full.iter().map(String::as_str).collect();
        run(&refs)
    }

    /// `vcs log` 列出的提交 ID，从新到旧。
    fn log(&self, doc_id: &str) -> Vec<String> {
        let output = self.vcs(&["log", "--project-dir", &self.root_str(), "--doc-id", doc_id]);
        assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
        stdout(&output)
            .lines()
            .filter(|line| !line.starts_with("共 "))
            .map(|line| line.split_whitespace().next().unwrap_or("").to_string())
            .collect()
    }

    /// 对象库里全部文件的字节。
    fn all_object_bytes(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for kind in ["blob", "commit"] {
            let root = self.root.join(".dnx/objects").join(kind);
            for prefix in std::fs::read_dir(&root).expect("应能读取") {
                for entry in
                    std::fs::read_dir(prefix.expect("条目应可读").path()).expect("应能读取")
                {
                    out.push(std::fs::read(entry.expect("条目应可读").path()).expect("应能读取"));
                }
            }
        }
        out
    }

    fn blob_path(&self, bytes: &[u8]) -> PathBuf {
        let id = dnx_vcs::ObjectId::hash(bytes).to_hex();
        self.root
            .join(".dnx/objects/blob")
            .join(&id[..2])
            .join(&id[2..])
    }

    fn read(&self, path: &Path) -> String {
        std::fs::read_to_string(path)
            .unwrap_or_else(|err| panic!("{} 应能读取：{err}", path.display()))
    }
}

fn commit_id(output: &std::process::Output) -> String {
    // 输出形如 `已提交 <id>（N 个资源）`：全角括号紧贴在 ID 后面。
    let text = stdout(output);
    let line = text.lines().next().expect("应有输出");
    let before_paren = line.split('（').next().unwrap_or(line);
    before_paren
        .split_whitespace()
        .nth(1)
        .expect("第一行应有提交 ID")
        .to_string()
}

#[test]
fn scenario_1_init_commit_nothing_to_commit_and_log() {
    let project = Project::new("s1");
    // 非法 doc-id 在命令行这一层就被拒绝：所有带 --doc-id 的命令一致退出 2。
    for operation in ["commit", "log", "tag", "checkout", "purge"] {
        let output = project.vcs(&[
            operation,
            "--project-dir",
            &project.root_str(),
            "--doc-id",
            "a/b",
        ]);
        assert_eq!(exit_code(&output), 2, "{operation}：{}", stderr(&output));
    }
    project.write_doc("a-1", "第一版正文\n", "", &[("图1.png", b"png-1")]);
    let v1 = project.commit_doc(
        "a-1",
        "第一版正文\n",
        "",
        &[("图1.png", b"png-1")],
        "第一版",
    );

    // 再提交一次：无改动，退出 1。
    let output = project.vcs(&[
        "commit",
        "--project-dir",
        &project.root_str(),
        "--doc-id",
        "a-1",
        "-m",
        "再来",
    ]);
    assert_eq!(exit_code(&output), 1, "{}", stdout(&output));
    assert!(
        stderr(&output).contains("没有需要提交的改动"),
        "{}",
        stderr(&output)
    );

    // 改正文、属性、资源后提交。
    std::fs::write(project.doc_dir("a-1").join("正文.md"), "第二版正文\n").expect("应能写入");
    std::fs::write(
        project.doc_dir("a-1").join("属性.toml"),
        "doc-id = \"a-1\"\ntitle = \"第二版标题\"\ndate = \"2026-12-29\"\n",
    )
    .expect("应能写入");
    std::fs::remove_file(project.doc_dir("a-1").join("资源/图1.png")).expect("应能删除");
    std::fs::write(project.doc_dir("a-1").join("资源/图2.png"), b"png-2").expect("应能写入");
    let v2 = commit_doc_again(&project, "a-1", "第二版");

    assert_eq!(project.log("a-1"), [v2.clone(), v1.clone()], "新在前");
}

fn commit_doc_again(project: &Project, doc_id: &str, message: &str) -> String {
    let output = project.vcs(&[
        "commit",
        "--project-dir",
        &project.root_str(),
        "--doc-id",
        doc_id,
        "-m",
        message,
    ]);
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    commit_id(&output)
}

#[test]
fn scenario_2_moving_the_document_directory_keeps_its_history() {
    let project = Project::new("s2");
    project.commit_doc("m-1", "一\n", "", &[], "一");
    let moved = project.root.join("别处/m-1");
    std::fs::create_dir_all(moved.parent().unwrap()).expect("应能建目录");
    std::fs::rename(project.doc_dir("m-1"), &moved).expect("应能移动");
    std::fs::write(moved.join("正文.md"), "二\n").expect("应能写入");
    let second = project.commit_dir("m-1", &moved, "二");
    assert_eq!(project.log("m-1").len(), 2);
    assert_eq!(project.log("m-1")[0], second);
    std::fs::write(moved.join("正文.md"), "三\n").expect("应能写入");
    project.commit_dir("m-1", &moved, "三");
    assert_eq!(project.log("m-1").len(), 3, "移动目录后历史连续");
}

#[test]
fn scenario_3_diff_prints_body_meta_and_assets() {
    let project = Project::new("s3");
    let v1 = project.commit_doc(
        "d-1",
        "第一行\n第二行\n",
        "signature = \"甲单位\"\n",
        &[("图1.png", b"1")],
        "一",
    );
    let v2 = project.commit_doc(
        "d-1",
        "第一行\n第二行改\n",
        "signature = \"\"\n",
        &[("图2.png", b"2")],
        "二",
    );

    let output = project.vcs(&[
        "diff",
        "--project-dir",
        &project.root_str(),
        "--from",
        &v1,
        "--to",
        &v2,
    ]);
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.contains("- 第二行\n") || text.contains("- 第二行"),
        "{text}"
    );
    assert!(text.contains("+ 第二行改"), "{text}");
    assert!(
        text.contains("~ 署名：\"甲单位\" → \"\"（显式空串）"),
        "署名从有值到空串：{text}"
    );
    assert!(
        text.contains("+ 资源/图2.png") && text.contains("- 资源/图1.png"),
        "{text}"
    );
    assert!(!text.contains("标题"), "标题没变就不报：{text}");

    // `--commit` 表示一次提交的改动；首个提交与"空"比较。
    let output = project.vcs(&[
        "diff",
        "--project-dir",
        &project.root_str(),
        "--commit",
        &v1,
    ]);
    let text = stdout(&output);
    assert!(
        text.contains("+ 第一行")
            && text.contains("~ 标题：（缺键） → \"标题\"")
            && text.contains("+ 资源/图1.png"),
        "{text}"
    );

    // 自己与自己比较：没有变化。
    let output = project.vcs(&[
        "diff",
        "--project-dir",
        &project.root_str(),
        "--from",
        &v2,
        "--to",
        &v2,
    ]);
    assert_eq!(exit_code(&output), 0);
    assert!(stdout(&output).contains("没有变化"));
}

#[test]
fn scenario_4_tags_and_illegal_names() {
    let project = Project::new("s4");
    let v1 = project.commit_doc("t-1", "一\n", "", &[], "一");
    let v2 = project.commit_doc("t-1", "二\n", "", &[], "二");
    let create = |name: &str, commit: &str| {
        project.vcs(&[
            "tag",
            "--project-dir",
            &project.root_str(),
            "--doc-id",
            "t-1",
            "--create",
            name,
            "--commit",
            commit,
        ])
    };
    assert_eq!(
        exit_code(&create("v1", &v1)),
        0,
        "{}",
        stderr(&create("v1", &v1))
    );
    assert_eq!(exit_code(&create("定稿", &v2)), 0);
    let output = project.vcs(&[
        "tag",
        "--project-dir",
        &project.root_str(),
        "--doc-id",
        "t-1",
        "--list",
    ]);
    let text = stdout(&output);
    assert!(
        text.contains(&format!("v1  {v1}")) && text.contains(&format!("定稿  {v2}")),
        "{text}"
    );

    for name in ["a/b", "..", "v1..v2", "a:b", "v1."] {
        let output = create(name, &v1);
        assert_eq!(exit_code(&output), 1, "{name}: {}", stdout(&output));
        assert!(
            stderr(&output).contains("不合法"),
            "{name}: {}",
            stderr(&output)
        );
    }
    let output = create("v1", &v2);
    assert_eq!(exit_code(&output), 1, "同名标签不覆盖");
    assert!(stderr(&output).contains("已有名为"), "{}", stderr(&output));
    let output = project.vcs(&[
        "tag",
        "--project-dir",
        &project.root_str(),
        "--doc-id",
        "t-1",
        "--list",
    ]);
    assert!(
        stdout(&output).contains(&format!("v1  {v1}")),
        "v1 仍指向原来的提交"
    );

    let output = project.vcs(&[
        "tag",
        "--project-dir",
        &project.root_str(),
        "--doc-id",
        "t-1",
        "--delete",
        "v1",
    ]);
    assert_eq!(exit_code(&output), 0);
    let output = project.vcs(&[
        "tag",
        "--project-dir",
        &project.root_str(),
        "--doc-id",
        "t-1",
        "--list",
    ]);
    assert!(!stdout(&output).contains("v1  "));
    let output = project.vcs(&[
        "tag",
        "--project-dir",
        &project.root_str(),
        "--doc-id",
        "t-1",
        "--delete",
        "v1",
    ]);
    assert_eq!(exit_code(&output), 1, "删不存在的标签");
}

#[test]
fn scenario_5_checkout_and_workspace_isolation() {
    let project = Project::new("s5");
    let v1 = project.commit_doc(
        "c-1",
        "第一版\n",
        "title = \"第一版标题\"\n",
        &[("图1.png", b"1")],
        "一",
    );
    let dir = project.doc_dir("c-1");
    std::fs::write(dir.join("正文.md"), "第二版\n").expect("应能写入");
    std::fs::remove_file(dir.join("资源/图1.png")).expect("应能删除");
    std::fs::write(dir.join("资源/图2.png"), b"2").expect("应能写入");
    let v2 = project.commit_dir("c-1", &dir, "二");
    project.commit_doc("c-2", "别的公文\n", "", &[], "别的公文");
    std::fs::write(dir.join("未跟踪.txt"), "作者自己放的").expect("应能写入");
    let project_toml = project.read(&project.root.join("project.toml"));

    // 工作区脏：不带 --force 被拒。
    std::fs::write(dir.join("正文.md"), "没提交的修改\n").expect("应能写入");
    let checkout = |extra: &[&str]| {
        let mut args: Vec<String> = vec![
            "checkout".to_string(),
            "--project-dir".to_string(),
            project.root_str(),
            "--doc-id".to_string(),
            "c-1".to_string(),
            "--commit".to_string(),
            v1.clone(),
        ];
        args.extend(extra.iter().map(|s| s.to_string()));
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        project.vcs(&refs)
    };
    let output = checkout(&[]);
    assert_eq!(exit_code(&output), 1);
    assert!(stderr(&output).contains("尚未提交"), "{}", stderr(&output));
    assert_eq!(
        project.read(&dir.join("正文.md")),
        "没提交的修改\n",
        "拒绝时不动工作区"
    );

    let output = checkout(&["--force"]);
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert_eq!(project.read(&dir.join("正文.md")), "第一版\n");
    assert_eq!(
        project.read(&dir.join("属性.toml")),
        "doc-id = \"c-1\"\ntitle = \"第一版标题\"\n"
    );
    assert_eq!(
        std::fs::read(dir.join("资源/图1.png")).expect("应存在"),
        b"1",
        "资源复原"
    );
    assert!(!dir.join("资源/图2.png").exists(), "多余资源被删");
    assert_eq!(
        project.read(&dir.join("未跟踪.txt")),
        "作者自己放的",
        "未跟踪文件原封不动"
    );
    assert_eq!(
        project.read(&project.doc_dir("c-2").join("正文.md")),
        "别的公文\n"
    );
    assert_eq!(
        project.read(&project.root.join("project.toml")),
        project_toml
    );
    assert_eq!(project.log("c-1")[0], v2, "ref 不变，历史不丢");
}

#[test]
fn scenario_6_historical_version_exports_with_the_current_template() {
    let project = Project::new("s6");
    let fonts = project.workspace.fonts_toml();
    let templates = samples_dir().join("templates");
    let out_dir = project.workspace.path("out");
    std::fs::create_dir_all(&out_dir).expect("应能建目录");

    // v1：样例公文原样。
    let doc_id = "notice-2026-001";
    let v1_body = std::fs::read_to_string(Path::new(&sample("notice.md"))).expect("应能读取");
    let v1_meta = std::fs::read_to_string(Path::new(&sample("notice.toml"))).expect("应能读取");
    let dir = project.doc_dir(doc_id);
    std::fs::create_dir_all(&dir).expect("应能建目录");
    std::fs::write(dir.join("正文.md"), &v1_body).expect("应能写入");
    std::fs::write(dir.join("属性.toml"), &v1_meta).expect("应能写入");
    let v1 = project.commit_dir(doc_id, &dir, "v1");

    // v2：标题与正文都改了。
    let v2_title = "第二版改过的标题";
    std::fs::write(
        dir.join("正文.md"),
        format!("{v1_body}\n第二版追加的一段。\n"),
    )
    .expect("应能写入");
    std::fs::write(
        dir.join("属性.toml"),
        v1_meta.replace("关于做好2026年度工作总结的通知", v2_title),
    )
    .expect("应能写入");
    project.commit_dir(doc_id, &dir, "v2");

    // 用当前选中的模板导出历史版本 v1（C-74：模板不进快照，历史版本按当前模板导出）。
    let target = out_dir.join("v1-内部稿.docx");
    let output = project.vcs(&[
        "export-docx",
        "--project-dir",
        &project.root_str(),
        "--commit",
        &v1,
        "--fonts",
        &fonts.display().to_string(),
        "--template",
        "内部稿",
        "--template-dir",
        &templates.display().to_string(),
        "-o",
        &target.display().to_string(),
    ]);
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert!(target.exists(), "应生成 docx");
    let parts =
        dnx_docx::zip::read_zip(&std::fs::read(&target).expect("应能读取")).expect("应能读回");
    let document = parts
        .iter()
        .find(|part| part.name == "word/document.xml")
        .map(|part| String::from_utf8_lossy(&part.data).into_owned())
        .expect("应有 document.xml");

    // 正文与标题是 v1 的，不是 v2 的。
    assert!(
        document.contains("关于做好2026年度工作总结的通知"),
        "标题应是 v1 的"
    );
    assert!(!document.contains(v2_title), "不应出现 v2 的标题");
    assert!(!document.contains("第二版追加的一段"), "不应出现 v2 的正文");

    // 页边距是当前模板的：内部稿上边距 40 mm，内置默认模板是 37 mm。
    let top = round_to_i32(mm_to_twips(40.0));
    let default_top = round_to_i32(mm_to_twips(37.0));
    assert_ne!(top, default_top);
    assert!(
        document.contains(&format!("w:top=\"{top}\"")),
        "应按内部稿的页边距导出，而不是默认模板的 {default_top}"
    );

    // `-o` 仅给裸文件名（当前目录）也能导出，且不留下暂存残留。
    let bare_output = std::process::Command::new(env!("CARGO_BIN_EXE_dnx-cli"))
        .current_dir(&out_dir)
        .args([
            "vcs",
            "export-docx",
            "--project-dir",
            &project.root_str(),
            "--commit",
            &v1,
            "--fonts",
            &fonts.display().to_string(),
            "--template",
            "内部稿",
            "--template-dir",
            &templates.display().to_string(),
            "-o",
            "v1-bare.docx",
        ])
        .output()
        .expect("dnx-cli 应能启动");
    assert_eq!(exit_code(&bare_output), 0, "{}", stderr(&bare_output));
    assert!(
        out_dir.join("v1-bare.docx").is_file(),
        "裸文件名也应生成 docx"
    );

    // `-o` 同目录下没有导出暂存残留。
    let leftovers: Vec<String> = std::fs::read_dir(&out_dir)
        .expect("应能读取")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".dnx-export-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert!(project.workspace.leftover_temporaries().is_empty());
}

#[test]
fn scenario_7_purge_removes_unique_objects_and_reports_shared_ones() {
    let project = Project::new("s7");
    let shared: &[u8] = b"shared-png-bytes";
    project.commit_doc(
        "p-a",
        "公文 A 独有的正文\n",
        "title = \"机密标题\"\n",
        &[("共用.png", shared)],
        "A1",
    );
    project.commit_doc(
        "p-a",
        "公文 A 独有的正文二\n",
        "title = \"机密标题二\"\n",
        &[("共用.png", shared)],
        "A2",
    );
    project.commit_doc("p-b", "公文 B 的正文\n", "", &[("共用.png", shared)], "B1");
    let shared_id = dnx_vcs::ObjectId::hash(shared);

    // 不删工作区。
    let output = project.vcs(&[
        "purge",
        "--project-dir",
        &project.root_str(),
        "--doc-id",
        "p-a",
    ]);
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("未删除"), "{text}");
    assert!(
        text.contains(&format!("  {shared_id}")),
        "共享对象要明确报告：{text}"
    );
    assert!(project.doc_dir("p-a").exists());
    for bytes in project.all_object_bytes() {
        let needle = "机密标题".as_bytes();
        assert!(
            !bytes.windows(needle.len()).any(|w| w == needle),
            "涉密标题还在对象库里"
        );
        assert!(
            !bytes.starts_with("公文 A 独有的正文".as_bytes()),
            "A 独有的正文还在"
        );
    }
    assert!(!project.root.join(".dnx/refs/docs/p-a").exists());
    assert!(project.blob_path(shared).exists(), "共享对象保留");
    assert_eq!(project.log("p-b").len(), 1, "公文 B 完好");
    let output = project.vcs(&["fsck", "--project-dir", &project.root_str()]);
    assert_eq!(exit_code(&output), 0, "{}", stdout(&output));

    // 删工作区。
    project.commit_doc("p-a", "又一份 A\n", "", &[], "A3");
    let output = project.vcs(&[
        "purge",
        "--project-dir",
        &project.root_str(),
        "--doc-id",
        "p-a",
        "--delete-workspace",
    ]);
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert!(!project.doc_dir("p-a").exists());
    assert!(project.doc_dir("p-b").exists());
    assert!(project.root.join("project.toml").exists());
}

#[test]
fn scenario_8_corruption_is_reported_by_fsck_and_orphans_are_collected_by_gc() {
    let project = Project::new("s8");
    project.commit_doc("f-1", "正文\n", "", &[("图.png", b"png")], "一");
    // 篡改正文对象。
    let body_id = dnx_vcs::ObjectId::hash("正文\n".as_bytes());
    let blob = project.blob_path("正文\n".as_bytes());
    let mut bytes = std::fs::read(&blob).expect("应能读取");
    bytes[0] ^= 0x01;
    std::fs::write(&blob, &bytes).expect("应能篡改");
    let output = project.vcs(&["fsck", "--project-dir", &project.root_str()]);
    assert_eq!(
        exit_code(&output),
        1,
        "有损坏时 fsck 退出 1：{}",
        stdout(&output)
    );
    assert!(
        stdout(&output).contains(&body_id.to_hex()),
        "报出具体的坏对象：{}",
        stdout(&output)
    );

    // 修好它，再植入孤儿对象。
    std::fs::write(&blob, "正文\n".as_bytes()).expect("应能修复");
    std::fs::create_dir_all(project.root.join(".dnx/objects/blob/ab")).expect("应能建目录");
    let orphan_hex = dnx_vcs::ObjectId::hash(b"orphan").to_hex();
    let orphan = project
        .root
        .join(".dnx/objects/blob")
        .join(&orphan_hex[..2])
        .join(&orphan_hex[2..]);
    std::fs::create_dir_all(orphan.parent().unwrap()).expect("应能建目录");
    std::fs::write(&orphan, b"orphan").expect("应能写入");
    let output = project.vcs(&["fsck", "--project-dir", &project.root_str()]);
    assert_eq!(exit_code(&output), 0, "孤儿不是损坏：{}", stderr(&output));
    assert!(
        stdout(&output).contains("不可达对象：0 个提交、1 个对象"),
        "报告孤儿：{}",
        stdout(&output)
    );
    assert!(stdout(&output).contains(&orphan_hex), "{}", stdout(&output));

    let output = project.vcs(&["gc", "--project-dir", &project.root_str()]);
    assert_eq!(exit_code(&output), 0);
    assert!(!orphan.exists());
    let output = project.vcs(&["fsck", "--project-dir", &project.root_str()]);
    assert_eq!(exit_code(&output), 0);
    assert!(
        !stdout(&output).contains("不可达对象："),
        "{}",
        stdout(&output)
    );
}

#[test]
fn scenario_9_a_stale_lock_blocks_commits_until_it_is_removed_explicitly() {
    let project = Project::new("s9");
    project.write_doc("l-1", "一\n", "", &[]);
    std::fs::write(
        project.root.join(".dnx/lock"),
        "pid=4242\ntimestamp=1700000000\n",
    )
    .expect("应能放置锁文件");

    let output = project.vcs(&[
        "commit",
        "--project-dir",
        &project.root_str(),
        "--doc-id",
        "l-1",
        "-m",
        "一",
    ]);
    assert_eq!(exit_code(&output), 1, "{}", stdout(&output));
    assert!(
        stderr(&output).contains("占用") && stderr(&output).contains("4242"),
        "{}",
        stderr(&output)
    );
    assert!(project.root.join(".dnx/lock").exists(), "库层不自动删锁");

    let output = project.vcs(&["unlock", "--project-dir", &project.root_str()]);
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert!(
        stdout(&output).contains("移除遗留的锁"),
        "{}",
        stdout(&output)
    );
    assert!(!project.root.join(".dnx/lock").exists());

    let output = project.vcs(&[
        "commit",
        "--project-dir",
        &project.root_str(),
        "--doc-id",
        "l-1",
        "-m",
        "一",
    ]);
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert_eq!(project.log("l-1").len(), 1);

    // 没有锁时 unlock 不报错。
    let output = project.vcs(&["unlock", "--project-dir", &project.root_str()]);
    assert_eq!(exit_code(&output), 0);
    assert!(stdout(&output).contains("没有遗留的锁"));
}

#[test]
fn scenario_10_meta_backup_export_and_restore() {
    let project = Project::new("s10");
    project.commit_doc(
        "b-1",
        "备份正文\n",
        "signature = \"\"\n",
        &[("图.png", b"png")],
        "一",
    );
    project.commit_doc("b-2", "另一份\n", "", &[], "一");
    let backup = project.workspace.path("备份.toml");
    // S5.1：项目说明与标签随 [project] 一起导出/恢复。
    std::fs::write(
        project.root.join("project.toml"),
        "name = \"项目\"\ntitle = \"默认标题\"\ndescription = \"项目说明\"\ntags = [\"工作\", \"年度\"]\n",
    )
    .expect("应能写入");

    let output = run(&[
        "meta-backup",
        "--export",
        "--project-dir",
        &project.root_str(),
        "--file",
        &backup.display().to_string(),
    ]);
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert!(backup.is_file());
    let exported = project.read(&backup);
    assert!(exported.contains("description = \"项目说明\""), "{exported}");
    assert!(exported.contains("tags = ["), "{exported}");
    assert!(
        exported.contains("\"工作\"") && exported.contains("\"年度\""),
        "{exported}"
    );

    // 改坏项目属性与一份公文属性，并删掉另一份的属性。
    std::fs::write(project.root.join("project.toml"), "name = \"被改坏\"\n").expect("应能写入");
    std::fs::write(
        project.doc_dir("b-1").join("属性.toml"),
        "doc-id = \"b-1\"\ntitle = \"被改坏\"\n",
    )
    .expect("应能写入");
    std::fs::remove_file(project.doc_dir("b-2").join("属性.toml")).expect("应能删除");
    let body_before = project.read(&project.doc_dir("b-1").join("正文.md"));

    let output = run(&[
        "meta-backup",
        "--restore",
        "--project-dir",
        &project.root_str(),
        "--file",
        &backup.display().to_string(),
    ]);
    assert_eq!(exit_code(&output), 0, "{}", stderr(&output));
    assert!(stdout(&output).contains("2 份公文"), "{}", stdout(&output));
    assert!(
        project
            .read(&project.root.join("project.toml"))
            .contains("默认标题"),
        "项目属性恢复"
    );
    let restored_project = project.read(&project.root.join("project.toml"));
    assert!(
        restored_project.contains("description = \"项目说明\""),
        "项目说明恢复：{restored_project}"
    );
    assert!(restored_project.contains("tags = ["), "项目标签恢复：{restored_project}");
    assert!(
        restored_project.contains("\"工作\"") && restored_project.contains("\"年度\""),
        "项目标签恢复：{restored_project}"
    );
    let restored = project.read(&project.doc_dir("b-1").join("属性.toml"));
    assert!(
        restored.contains("signature = \"\""),
        "显式空串原样恢复：{restored}"
    );
    assert!(!restored.contains("被改坏"));
    assert!(
        project.doc_dir("b-2/属性.toml").is_file(),
        "被删的属性恢复出来"
    );
    // 被覆盖前的旧版留在各自的 .bak 里。
    assert!(
        project
            .read(&project.root.join("project.toml.bak"))
            .contains("被改坏")
    );
    assert!(
        project
            .read(&project.doc_dir("b-1").join("属性.toml.bak"))
            .contains("被改坏")
    );
    // 正文与资源未受影响。
    assert_eq!(
        project.read(&project.doc_dir("b-1").join("正文.md")),
        body_before
    );
    assert_eq!(
        std::fs::read(project.doc_dir("b-1").join("资源/图.png")).expect("应存在"),
        b"png"
    );

    // 坏备份：拒绝恢复，工作区零改动。
    let broken = project.workspace.path("坏备份.toml");
    std::fs::write(&broken, "format_version = 2\n").expect("应能写入");
    let output = run(&[
        "meta-backup",
        "--restore",
        "--project-dir",
        &project.root_str(),
        "--file",
        &broken.display().to_string(),
    ]);
    assert_eq!(exit_code(&output), 1);
    assert!(stderr(&output).contains("格式版本"), "{}", stderr(&output));
    assert!(
        project
            .read(&project.root.join("project.toml"))
            .contains("默认标题")
    );

    // 用法错误：--export 与 --restore 必须二选一。
    let output = run(&[
        "meta-backup",
        "--project-dir",
        &project.root_str(),
        "--file",
        "x",
    ]);
    assert_eq!(exit_code(&output), 2);
}

#[test]
fn scenario_11_doc_id_rules_agree_between_dnx_doc_and_dnx_vcs() {
    let workspace = Workspace::new("s11");
    let project_toml = workspace.write("project.toml", "name = \"x\"\ntitle = \"t\"\n");
    let cases: Vec<&str> = vec![
        "notice-001",
        "通知-乙",
        "doc.a.1",
        "a b",
        "a=b",
        "v1..v2",
        ".hidden",
        "CON", // 合法
        "",
        "a/b",
        "a\\b",
        ".",
        "..",
        "a:b",
        "C:xx",
        "a<b",
        "a|b",
        "a?b",
        "a*b",
        "a\"b",
        "a\tb",
        "trailing.",
        "trailing ",
    ];
    let mut accepted = 0;
    for (index, doc_id) in cases.iter().enumerate() {
        let meta = workspace.write(
            &format!("case-{index}/属性.toml"),
            &format!("doc-id = \"{doc_id}\"\ntitle = \"t\"\n"),
        );
        let by_doc = dnx_doc::load_meta(&project_toml, &meta).is_ok();
        let by_vcs = dnx_vcs::validate_doc_id(doc_id).is_ok();
        assert_eq!(
            by_doc, by_vcs,
            "`{doc_id:?}`：dnx-doc 接受={by_doc}，dnx-vcs 接受={by_vcs}"
        );
        if by_doc {
            accepted += 1;
        }
    }
    assert_eq!(accepted, 8, "合法样例应当全部被接受");
    assert!(dnx_vcs::validate_doc_id("a/b").is_err());
}
