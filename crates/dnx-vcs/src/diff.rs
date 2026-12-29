//! 两次提交之间的差异对比（[版本管理设计 §6.1]，R-04）。
//!
//! 输出的是纯数据，不含任何显示样式：命令行照着打印，界面层的抽屉照着着色。
//! 三部分各自独立：
//!
//! - **正文**：两个正文 blob 的行级差异，由 `similar` 计算；每行保留自己的行尾换行符。
//! - **属性**：标题、署名、成文日期三个字段的变化。"键缺失"（回落项目级默认值）与
//!   "显式写成空串"（作者主动清空）是两种状态，必须分得开（C-16）。
//! - **资源**：只比较清单里的对象 ID，不读资源本身——多大的图片都不影响速度。
//!
//! 全部是只读操作，不加锁；读到的每个提交与 blob 都经过哈希校验。
//!
//! [版本管理设计 §6.1]: ../../docs/长期/版本管理设计.md

use similar::{ChangeTag, TextDiff};

use crate::commit::Commit;
use crate::error::VcsError;
use crate::id::ObjectId;
use crate::store::Repository;

/// 两次提交之间的全部差异。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDiff {
    /// 正文的行级差异，按在文件中出现的顺序排列。
    pub body: Vec<LineChange>,
    /// 发生变化的属性字段，固定按标题、署名、成文日期的顺序排列。
    pub meta: Vec<MetaFieldChange>,
    /// 资源清单的变化，按相对路径升序排列。
    pub assets: Vec<AssetChange>,
}

impl CommitDiff {
    /// 三部分都没有变化。正文的 `Equal` 行不算变化：两个版本内容相同时 `body` 里全是相同行。
    pub fn is_empty(&self) -> bool {
        self.body
            .iter()
            .all(|line| matches!(line, LineChange::Equal(_)))
            && self.meta.is_empty()
            && self.assets.is_empty()
    }
}

/// 正文里的一行在差异中的角色。文本保留行尾换行符；最后一行没有换行符时也没有。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineChange {
    /// 两个版本里都有、内容相同的一行。
    Equal(String),
    /// 只在后一个版本里有的行。
    Insert(String),
    /// 只在前一个版本里有的行。
    Delete(String),
}

/// 参与差异对比的属性字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaField {
    /// 标题。
    Title,
    /// 署名。
    Signature,
    /// 成文日期。
    Date,
}

impl MetaField {
    /// 属性文件里的键名。
    pub fn key(self) -> &'static str {
        match self {
            MetaField::Title => "title",
            MetaField::Signature => "signature",
            MetaField::Date => "date",
        }
    }
}

/// 属性字段在某个版本里的状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetaValue {
    /// 属性文件里没有这个键：文档级缺键，回落到项目级默认值。
    Absent,
    /// 属性文件里显式写成了空串：作者主动清空，不回落项目级默认值。
    Blank,
    /// 有具体的值。
    Present(String),
}

impl MetaValue {
    /// 这一个键在属性文件里的状态。值不是字符串时（历史数据里才会出现）按它的文本形式算"有值"。
    fn of(table: &toml::Table, field: MetaField) -> Self {
        match table.get(field.key()) {
            None => MetaValue::Absent,
            Some(value) => match value.as_str() {
                Some("") => MetaValue::Blank,
                Some(text) => MetaValue::Present(text.to_string()),
                None => MetaValue::Present(value.to_string()),
            },
        }
    }
}

/// 一个属性字段的变化。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaFieldChange {
    /// 哪个字段。
    pub field: MetaField,
    /// 前一个版本里的状态。
    pub before: MetaValue,
    /// 后一个版本里的状态。
    pub after: MetaValue,
}

/// 资源清单里的一条变化。内容是否变化只看对象 ID。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetChange {
    /// 只在后一个版本里的资源。
    Added {
        /// 资源的相对路径。
        path: String,
        /// 后一个版本里它的对象 ID。
        after: ObjectId,
    },
    /// 只在前一个版本里的资源。
    Removed {
        /// 资源的相对路径。
        path: String,
        /// 前一个版本里它的对象 ID。
        before: ObjectId,
    },
    /// 两个版本里路径相同、内容不同。
    Modified {
        /// 资源的相对路径。
        path: String,
        /// 前一个版本里它的对象 ID。
        before: ObjectId,
        /// 后一个版本里它的对象 ID。
        after: ObjectId,
    },
}

impl Repository {
    /// 任意两次提交之间的差异。两次提交不必相邻，也不要求属于同一份公文。
    pub fn diff(&self, from: ObjectId, to: ObjectId) -> Result<CommitDiff, VcsError> {
        let from = self.read_commit(from)?;
        let to = self.read_commit(to)?;
        self.diff_commits(Some(&from), &to)
    }

    /// 一次提交带来的改动：与它的父提交比较。首个提交没有父提交，
    /// 与"空正文、空属性、空资源清单"比较，所以全部内容都算新增。
    pub fn diff_commit(&self, commit_id: ObjectId) -> Result<CommitDiff, VcsError> {
        let to = self.read_commit(commit_id)?;
        let from = match to.parent {
            Some(parent) => Some(self.read_commit(parent)?),
            None => None,
        };
        self.diff_commits(from.as_ref(), &to)
    }

    /// 两个提交（前一个可以为空）的三部分差异。
    fn diff_commits(&self, from: Option<&Commit>, to: &Commit) -> Result<CommitDiff, VcsError> {
        Ok(CommitDiff {
            body: diff_bodies(self.body_text(from)?, self.body_text(Some(to))?),
            meta: self.diff_attributes(from, to)?,
            assets: diff_assets(
                from.map(|commit| commit.assets.as_slice()).unwrap_or(&[]),
                &to.assets,
            ),
        })
    }

    /// 读出并校验一个提交的正文，必须是合法 UTF-8。
    fn body_text(&self, commit: Option<&Commit>) -> Result<String, VcsError> {
        let Some(commit) = commit else {
            return Ok(String::new());
        };
        let bytes = self.read_blob(commit.blob)?;
        String::from_utf8(bytes).map_err(|_| VcsError::NotUtf8 {
            id: commit.blob,
            what: "正文",
        })
    }

    /// 读出两个提交的属性，逐字段比较；只返回发生变化的字段。
    fn diff_attributes(
        &self,
        from: Option<&Commit>,
        to: &Commit,
    ) -> Result<Vec<MetaFieldChange>, VcsError> {
        let before = self.attribute_values(from)?;
        let after = self.attribute_values(Some(to))?;
        Ok([MetaField::Title, MetaField::Signature, MetaField::Date]
            .into_iter()
            .zip(before.into_iter().zip(after))
            .filter_map(|(field, (before, after))| {
                (before != after).then_some(MetaFieldChange {
                    field,
                    before,
                    after,
                })
            })
            .collect())
    }

    /// 读出并校验一个提交的属性，取出三个字段的状态。没有提交时三个字段都算"缺失"。
    fn attribute_values(&self, commit: Option<&Commit>) -> Result<[MetaValue; 3], VcsError> {
        let Some(commit) = commit else {
            return Ok([MetaValue::Absent, MetaValue::Absent, MetaValue::Absent]);
        };
        let bytes = self.read_blob(commit.meta)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| VcsError::NotUtf8 {
            id: commit.meta,
            what: "属性",
        })?;
        // 原样解析：`toml` 自己会跳过开头的 UTF-8 BOM。
        let table: toml::Table = text.parse().map_err(|err| VcsError::InvalidCommitFormat {
            id: commit.meta,
            reason: format!("提交引用的属性对象不是合法的 TOML（{err}）"),
        })?;
        Ok([
            MetaValue::of(&table, MetaField::Title),
            MetaValue::of(&table, MetaField::Signature),
            MetaValue::of(&table, MetaField::Date),
        ])
    }
}

/// 正文的行级差异。`similar` 按行切分并保留每行的行尾换行符，这里只做类型转换。
fn diff_bodies(from: String, to: String) -> Vec<LineChange> {
    TextDiff::from_lines(&from, &to)
        .iter_all_changes()
        .map(|change| {
            let line = change.value().to_string();
            match change.tag() {
                ChangeTag::Equal => LineChange::Equal(line),
                ChangeTag::Delete => LineChange::Delete(line),
                ChangeTag::Insert => LineChange::Insert(line),
            }
        })
        .collect()
}

/// 比较两份都已按路径升序的资源清单：同步向前走，路径相同的比对象 ID，
/// 只在一边出现的记为新增或删除。
fn diff_assets(from: &[crate::AssetEntry], to: &[crate::AssetEntry]) -> Vec<AssetChange> {
    let mut changes = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < from.len() && j < to.len() {
        let (old, new) = (&from[i], &to[j]);
        match old.path.as_bytes().cmp(new.path.as_bytes()) {
            std::cmp::Ordering::Equal => {
                if old.blob != new.blob {
                    changes.push(AssetChange::Modified {
                        path: new.path.clone(),
                        before: old.blob,
                        after: new.blob,
                    });
                }
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => {
                changes.push(AssetChange::Removed {
                    path: old.path.clone(),
                    before: old.blob,
                });
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                changes.push(AssetChange::Added {
                    path: new.path.clone(),
                    after: new.blob,
                });
                j += 1;
            }
        }
    }
    changes.extend(from[i..].iter().map(|entry| AssetChange::Removed {
        path: entry.path.clone(),
        before: entry.blob,
    }));
    changes.extend(to[j..].iter().map(|entry| AssetChange::Added {
        path: entry.path.clone(),
        after: entry.blob,
    }));
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Project;

    /// 用给定的正文、追加属性与资源做一次提交，返回提交 ID。
    fn commit(
        project: &Project,
        dir: &std::path::Path,
        body: &str,
        extra_attributes: &str,
        assets: &[(&str, &[u8])],
        timestamp: u64,
    ) -> ObjectId {
        std::fs::write(dir.join(crate::snapshot::BODY_FILE), body).expect("正文应能写入");
        // 调用方自己给了 title 时就不再写默认标题，免得键重复。
        let title = if extra_attributes.contains("title =") {
            ""
        } else {
            "title = \"标题\"\n"
        };
        std::fs::write(
            dir.join(crate::snapshot::META_FILE),
            format!("doc-id = \"notice-001\"\n{title}{extra_attributes}"),
        )
        .expect("属性应能写入");
        let assets_dir = dir.join("资源");
        if assets_dir.exists() {
            std::fs::remove_dir_all(&assets_dir).expect("应能清空资源目录");
        }
        for (relative, bytes) in assets {
            project.write_asset(dir, relative, bytes);
        }
        project
            .repository
            .commit_at_time("notice-001", dir, "说明", timestamp)
            .expect("应能提交")
            .id
    }

    fn insertions<'a>(lines: impl IntoIterator<Item = &'a LineChange>) -> Vec<&'a str> {
        lines
            .into_iter()
            .filter_map(|line| match line {
                LineChange::Insert(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn body_changes_are_reported_line_by_line() {
        let project = Project::new("diff-body");
        let dir = project.write_doc("notice-001", "", "");
        let first = commit(
            &project,
            &dir,
            "# 标题\n\n第一段。\n第二段。\n",
            "",
            &[],
            1_000,
        );
        let second = commit(
            &project,
            &dir,
            "# 标题\n\n第一段改过了。\n第二段。\n插入的一段。\n",
            "",
            &[],
            2_000,
        );

        let diff = project.repository.diff(first, second).expect("应能比较");
        assert_eq!(
            diff.body,
            vec![
                LineChange::Equal("# 标题\n".to_string()),
                LineChange::Equal("\n".to_string()),
                LineChange::Delete("第一段。\n".to_string()),
                LineChange::Insert("第一段改过了。\n".to_string()),
                LineChange::Equal("第二段。\n".to_string()),
                LineChange::Insert("插入的一段。\n".to_string()),
            ]
        );
        assert!(diff.meta.is_empty());
        assert!(diff.assets.is_empty());
        assert!(!diff.is_empty());

        // 删行：从后一个版本回到前一个版本，删除与新增互换。
        let reverse = project.repository.diff(second, first).expect("应能比较");
        assert_eq!(
            insertions(&reverse.body),
            ["第一段。\n"],
            "反向比较时，原先删掉的行变成新增"
        );

        // 内容相同的两个版本：正文里全是相同行，整体不算有变化。
        assert!(
            project
                .repository
                .diff(first, first)
                .expect("应能比较")
                .is_empty()
        );
    }

    #[test]
    fn identical_bodies_produce_only_equal_lines() {
        let project = Project::new("diff-equal");
        let dir = project.write_doc("notice-001", "", "");
        let text = "第一行\n\n第三行没有换行符";
        let first = commit(&project, &dir, text, "", &[], 1_000);
        let second = commit(&project, &dir, text, "signature = \"某单位\"\n", &[], 2_000);

        let diff = project.repository.diff(first, second).expect("应能比较");
        assert_eq!(
            diff.body,
            vec![
                LineChange::Equal("第一行\n".to_string()),
                LineChange::Equal("\n".to_string()),
                LineChange::Equal("第三行没有换行符".to_string()),
            ],
            "空行保留，末行没有换行符也原样保留"
        );
        assert!(!diff.is_empty(), "署名变了，所以整体算有变化");
    }

    #[test]
    fn a_change_of_line_endings_alone_counts_as_a_change() {
        let project = Project::new("diff-eol");
        let dir = project.write_doc("notice-001", "", "");
        let first = commit(&project, &dir, "第一行\r\n第二行\r\n", "", &[], 1_000);
        let second = commit(&project, &dir, "第一行\n第二行\n", "", &[], 2_000);

        let diff = project.repository.diff(first, second).expect("应能比较");
        assert_eq!(
            diff.body.len(),
            4,
            "CRLF 与 LF 的行不会被当成同一行：{:?}",
            diff.body
        );
        assert!(
            diff.body
                .iter()
                .all(|line| matches!(line, LineChange::Delete(_) | LineChange::Insert(_)))
        );
    }

    #[test]
    fn a_first_commit_is_all_insertions() {
        let project = Project::new("diff-first");
        let dir = project.write_doc("notice-001", "", "");
        let first = commit(
            &project,
            &dir,
            "正文。\n",
            "signature = \"\"\n",
            &[("图.png", b"png")],
            1_000,
        );

        let diff = project.repository.diff_commit(first).expect("应能比较");
        assert_eq!(diff.body, vec![LineChange::Insert("正文。\n".to_string())]);
        assert_eq!(
            diff.meta,
            vec![
                MetaFieldChange {
                    field: MetaField::Title,
                    before: MetaValue::Absent,
                    after: MetaValue::Present("标题".to_string()),
                },
                // 署名从"缺失"变成"显式空串"：也算变化。
                MetaFieldChange {
                    field: MetaField::Signature,
                    before: MetaValue::Absent,
                    after: MetaValue::Blank,
                },
            ]
        );
        assert_eq!(
            diff.assets,
            vec![AssetChange::Added {
                path: "资源/图.png".to_string(),
                after: ObjectId::hash(b"png"),
            }]
        );
    }

    #[test]
    fn attribute_changes_keep_missing_and_blank_apart() {
        let project = Project::new("diff-meta");
        let dir = project.write_doc("notice-001", "正文\n", "");
        let first = commit(&project, &dir, "正文\n", "", &[], 1_000);
        let second = commit(
            &project,
            &dir,
            "正文\n",
            // 署名：缺失 → 有值；日期：缺失 → 显式空串。
            "signature = \"某单位\"\ndate = \"\"\n",
            &[],
            2_000,
        );
        let third = commit(
            &project,
            &dir,
            "正文\n",
            // 署名：有值 → 显式空串。
            "signature = \"\"\ndate = \"\"\n",
            &[],
            3_000,
        );

        let diff = project.repository.diff(first, second).expect("应能比较");
        assert_eq!(
            diff.meta,
            vec![
                MetaFieldChange {
                    field: MetaField::Signature,
                    before: MetaValue::Absent,
                    after: MetaValue::Present("某单位".to_string()),
                },
                MetaFieldChange {
                    field: MetaField::Date,
                    before: MetaValue::Absent,
                    after: MetaValue::Blank,
                },
            ]
        );

        let diff = project.repository.diff(second, third).expect("应能比较");
        assert_eq!(
            diff.meta,
            vec![MetaFieldChange {
                field: MetaField::Signature,
                before: MetaValue::Present("某单位".to_string()),
                after: MetaValue::Blank,
            }]
        );

        // 改标题排在署名前面。
        let fourth = commit(
            &project,
            &dir,
            "正文\n",
            "title = \"新标题\"\nsignature = \"另一单位\"\ndate = \"\"\n",
            &[],
            4_000,
        );
        let diff = project.repository.diff(third, fourth).expect("应能比较");
        let fields: Vec<MetaField> = diff.meta.iter().map(|change| change.field).collect();
        assert_eq!(fields, [MetaField::Title, MetaField::Signature]);

        // 属性完全没变：不报任何字段。
        let fifth = commit(
            &project,
            &dir,
            "正文改了\n",
            "title = \"新标题\"\nsignature = \"另一单位\"\ndate = \"\"\n",
            &[],
            5_000,
        );
        assert!(
            project
                .repository
                .diff(fourth, fifth)
                .expect("应能比较")
                .meta
                .is_empty()
        );
    }

    #[test]
    fn asset_changes_are_listed_without_reading_the_files() {
        let project = Project::new("diff-assets");
        let dir = project.write_doc("notice-001", "正文\n", "");
        let first = commit(
            &project,
            &dir,
            "正文\n",
            "",
            &[("图/甲.png", b"\x00\xFFpng-1"), ("乙.jpg", b"jpg-1")],
            1_000,
        );
        let second = commit(
            &project,
            &dir,
            "正文\n",
            "",
            // 甲被替换（同名、内容不同），乙被删除，新增丙。
            &[("图/甲.png", b"\x00\xFFpng-2"), ("丙.gif", b"gif")],
            2_000,
        );

        let diff = project.repository.diff(first, second).expect("应能比较");
        assert_eq!(
            diff.assets,
            vec![
                // 按路径的 UTF-8 字节序：`丙`（E4 B8）、`乙`（E4 B9）、`图`（E5）。
                AssetChange::Added {
                    path: "资源/丙.gif".to_string(),
                    after: ObjectId::hash(b"gif"),
                },
                AssetChange::Removed {
                    path: "资源/乙.jpg".to_string(),
                    before: ObjectId::hash(b"jpg-1"),
                },
                AssetChange::Modified {
                    path: "资源/图/甲.png".to_string(),
                    before: ObjectId::hash(b"\x00\xFFpng-1"),
                    after: ObjectId::hash(b"\x00\xFFpng-2"),
                },
            ],
            "按路径字节序升序；二进制资源不做内容对比，只比对象 ID"
        );

        let third = commit(
            &project,
            &dir,
            "正文换了\n",
            "",
            &[("图/甲.png", b"\x00\xFFpng-2"), ("丙.gif", b"gif")],
            3_000,
        );
        let diff = project.repository.diff(second, third).expect("应能比较");
        assert!(diff.assets.is_empty(), "资源没动就不报资源变化");
        assert!(!diff.is_empty(), "正文变了");

        // 把后一个版本的全部资源删光：只剩删除项。
        let bare = commit(&project, &dir, "正文换了\n", "", &[], 4_000);
        let diff = project.repository.diff(third, bare).expect("应能比较");
        assert_eq!(
            diff.assets,
            vec![
                AssetChange::Removed {
                    path: "资源/丙.gif".to_string(),
                    before: ObjectId::hash(b"gif"),
                },
                AssetChange::Removed {
                    path: "资源/图/甲.png".to_string(),
                    before: ObjectId::hash(b"\x00\xFFpng-2"),
                },
            ],
            "按路径字节序：`丙` 排在 `图/` 前面"
        );
    }

    #[test]
    fn a_corrupt_object_stops_the_comparison() {
        let project = Project::new("diff-corrupt");
        let dir = project.write_doc("notice-001", "", "");
        let first = commit(&project, &dir, "第一版\n", "", &[], 1_000);
        let second = commit(
            &project,
            &dir,
            "第二版\n",
            "signature = \"某单位\"\n",
            &[],
            2_000,
        );
        let second_record = project
            .repository
            .head("notice-001")
            .expect("应能查询")
            .expect("应有提交");

        let tamper = |id: ObjectId| {
            let path = project
                .scratch
                .path()
                .join(".dnx/objects/blob")
                .join(id.prefix())
                .join(id.rest());
            let mut bytes = std::fs::read(&path).expect("对象文件应存在");
            bytes[0] ^= 0x01;
            std::fs::write(&path, &bytes).expect("应能写入");
        };

        tamper(second_record.commit.meta);
        let err = project
            .repository
            .diff(first, second)
            .expect_err("属性被篡改应报错");
        assert!(
            matches!(err, VcsError::CorruptObject { kind: crate::ObjectKind::Blob, id, .. } if id == second_record.commit.meta),
            "{err}"
        );

        // 正文先于属性读取，所以这回报的是正文对象。
        tamper(second_record.commit.blob);
        let err = project
            .repository
            .diff_commit(second)
            .expect_err("正文被篡改应报错");
        assert!(
            matches!(err, VcsError::CorruptObject { kind: crate::ObjectKind::Blob, id, .. } if id == second_record.commit.blob),
            "{err}"
        );
    }

    #[test]
    fn a_body_that_is_not_utf8_is_an_error_not_a_guess() {
        let project = Project::new("diff-not-utf8");
        // 绕过提交协议，直接造一个正文不是 UTF-8 的提交对象。
        let commit = Commit {
            version: 1,
            blob: project
                .repository
                .write_blob(&[0xFF, 0xFE, b'a'])
                .expect("应能写入"),
            meta: project
                .repository
                .write_blob(b"doc-id = \"notice-001\"\n")
                .expect("应能写入"),
            assets: Vec::new(),
            parent: None,
            timestamp: 1,
            message: String::new(),
        };
        let id = project.repository.write_commit(&commit).expect("应能写入");

        let err = project.repository.diff_commit(id).expect_err("应报错");
        assert_eq!(
            err,
            VcsError::NotUtf8 {
                id: commit.blob,
                what: "正文",
            }
        );
    }

    #[test]
    fn attributes_that_are_not_valid_toml_are_an_error() {
        let project = Project::new("diff-bad-meta");
        let commit = Commit {
            version: 1,
            blob: project
                .repository
                .write_blob("正文".as_bytes())
                .expect("应能写入"),
            meta: project
                .repository
                .write_blob(b"doc-id = ")
                .expect("应能写入"),
            assets: Vec::new(),
            parent: None,
            timestamp: 1,
            message: String::new(),
        };
        let id = project.repository.write_commit(&commit).expect("应能写入");

        let err = project.repository.diff_commit(id).expect_err("应报错");
        assert!(
            matches!(err, VcsError::InvalidCommitFormat { id: reported, ref reason } if reported == commit.meta && reason.contains("TOML")),
            "{err}"
        );
    }
}
