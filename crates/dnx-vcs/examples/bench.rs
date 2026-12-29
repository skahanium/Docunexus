//! 阶段 2 的性能基准（S2.7，性能策略 §2 / §3.3 / §4）。
//!
//! ```bash
//! cargo run --release -p dnx-vcs --example bench
//! ```
//!
//! 构造一份约 8 页的公文（正文约 5000 字）配 5 张各约 200 KB 的图片，提交 20 次（每次改正文
//! 并替换一张图）；提交、`fsck`、`purge` + `gc` 各跑 7 次取中位数。对象库建在系统临时目录里，
//! 测完删除。只输出数字，不设阈值——是否达标由人对照性能策略判断。

use std::path::PathBuf;
use std::time::Instant;

use dnx_vcs::{PurgeOptions, Repository};

/// 8 页正文：22 行 × 每行 28 字，约 5000 字。
fn page_body(round: usize) -> String {
    let mut text = String::from("# 关于开展年度检查的通知\n\n");
    for line in 0..22 * 8 {
        text.push_str(&format!("第{round}轮第{line}行：各地区、各部门要认真贯彻执行有关要求，按时完成自查并报送材料。\n"));
    }
    text
}

/// 第 `round` 轮的图片：5 张各约 200 KB，每轮替换其中一张。
fn images(round: usize) -> Vec<(&'static str, Vec<u8>)> {
    (0..5)
        .map(|index| {
            let seed = if index == round % 5 { round } else { 0 };
            let bytes: Vec<u8> = (0..200_000u32)
                .map(|i| ((i as u64 * 31 + seed as u64) & 0xFF) as u8)
                .collect();
            let name = match index {
                0 => "图一.png",
                1 => "图二.png",
                2 => "图三.png",
                3 => "图四.png",
                _ => "图五.png",
            };
            (name, bytes)
        })
        .collect()
}

fn fresh_project(tag: &str) -> (PathBuf, Repository, PathBuf) {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!(
        "dnx-vcs-bench-{}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        tag
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("临时目录应能建");
    let doc_dir = root.join("docs").join("bench-001");
    std::fs::create_dir_all(doc_dir.join("资源")).expect("目录应能建");
    std::fs::write(
        doc_dir.join("属性.toml"),
        "doc-id = \"bench-001\"\ntitle = \"基准公文\"\n",
    )
    .expect("应能写入");
    let repository = Repository::init(&root).expect("应能初始化");
    (root, repository, doc_dir)
}

fn write_round(doc_dir: &std::path::Path, round: usize) {
    std::fs::write(doc_dir.join("正文.md"), page_body(round)).expect("应能写入");
    for (name, bytes) in images(round) {
        std::fs::write(doc_dir.join("资源").join(name), bytes).expect("应能写入");
    }
}

fn median(samples: &mut [f64]) -> f64 {
    samples.sort_by(|a, b| a.partial_cmp(b).expect("没有 NaN"));
    samples[samples.len() / 2]
}

fn ms(elapsed: std::time::Duration) -> f64 {
    elapsed.as_secs_f64() * 1000.0
}

fn main() {
    // 提交：20 次提交逐次计时，取中位数；重复 7 个项目再取总中位数。
    let mut commit_ms = Vec::new();
    for run in 0..7 {
        let (root, repository, doc_dir) = fresh_project("commit");
        let mut rounds = Vec::new();
        for round in 0..20 {
            write_round(&doc_dir, round);
            let start = Instant::now();
            repository
                .commit("bench-001", &doc_dir, "基准提交")
                .expect("应能提交");
            rounds.push(ms(start.elapsed()));
        }
        commit_ms.push(median(&mut rounds));
        let _ = std::fs::remove_dir_all(&root);
        eprintln!(
            "提交 第 {} 个项目：中位数 {:.2} ms",
            run + 1,
            commit_ms[run]
        );
    }

    // fsck：在同一个 20 次提交的版本库上跑 7 次。
    let (root, repository, doc_dir) = fresh_project("fsck");
    for round in 0..20 {
        write_round(&doc_dir, round);
        repository
            .commit("bench-001", &doc_dir, "基准提交")
            .expect("应能提交");
    }
    let mut fsck_ms = Vec::new();
    for _ in 0..7 {
        let start = Instant::now();
        let report = repository.fsck().expect("应能校验");
        assert!(report.is_clean());
        fsck_ms.push(ms(start.elapsed()));
    }

    // purge + gc：各自在新版本库上跑 7 次（它们是破坏性操作）。
    let mut purge_ms = Vec::new();
    let mut gc_ms = Vec::new();
    for _ in 0..7 {
        let (root, repository, doc_dir) = fresh_project("purge");
        for round in 0..20 {
            write_round(&doc_dir, round);
            repository
                .commit("bench-001", &doc_dir, "基准提交")
                .expect("应能提交");
        }
        let start = Instant::now();
        repository
            .purge(
                "bench-001",
                PurgeOptions {
                    delete_workspace: false,
                },
            )
            .expect("应能清除");
        purge_ms.push(ms(start.elapsed()));
        let start = Instant::now();
        repository.gc().expect("应能回收");
        gc_ms.push(ms(start.elapsed()));
        let _ = std::fs::remove_dir_all(&root);
    }
    let _ = std::fs::remove_dir_all(&root);

    println!(
        "提交（20 次提交的中位数，再取 7 个项目的中位数）：{:.2} ms",
        median(&mut commit_ms)
    );
    println!(
        "fsck（20 次提交的版本库，7 次中位数）：{:.2} ms",
        median(&mut fsck_ms)
    );
    println!("purge（7 次中位数）：{:.2} ms", median(&mut purge_ms));
    println!(
        "gc（purge 之后再跑，7 次中位数）：{:.2} ms",
        median(&mut gc_ms)
    );
}
