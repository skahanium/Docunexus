//! 公文字体配置表单（《界面与交互规范》§7、C-18 / C-19 / C-64）。
//!
//! 表单做成独立组件 [`FontSetupForm`]；S5.8 移除启动门禁页后，只在设置悬浮面板的
//! “字体”子页用 `show_compact_form` 渲染。
//! 六个槽按固定顺序排列；只在字体文件是含多个 face 的集合时显示 face 下拉。

use std::path::{Path, PathBuf};

use cpui::{FileDialog, Ui};
use dnx_doc::{load_font_config, load_fonts, save_font_config};
use dnx_font::{DetectionReport, FontConfig, FontFaceIndices, FontTarget, LoadedFont};

use crate::fonts::FontIssue;

use super::theme::{
    CONTROL_HEIGHT, FACE_SELECT_WIDTH, FONT_LABEL_WIDTH, RADIUS_MD, SPACE_1, SPACE_2, SPACE_3,
    TEXT_BODY, TEXT_CAPTION, TEXT_SECTION, Tokens,
};

/// 六个字体槽的内部标识（与 `fonts.toml` 键名一致）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// 小标宋。
    XiaoBiaoSong,
    /// 仿宋。
    FangSong,
    /// 黑体。
    HeiTi,
    /// 楷体。
    KaiTi,
    /// 宋体。
    SongTi,
    /// 扩展 B 补充字体（可选）。
    ExtB,
}

impl Slot {
    /// 固定顺序的全部六个槽。
    pub const ALL: [Self; 6] = [
        Self::XiaoBiaoSong,
        Self::FangSong,
        Self::HeiTi,
        Self::KaiTi,
        Self::SongTi,
        Self::ExtB,
    ];

    /// 配置键名。
    pub fn key(self) -> &'static str {
        match self {
            Self::XiaoBiaoSong => "xiao_biao_song",
            Self::FangSong => "fang_song",
            Self::HeiTi => "hei_ti",
            Self::KaiTi => "kai_ti",
            Self::SongTi => "song_ti",
            Self::ExtB => "ext_b",
        }
    }

    /// 界面显示的角色名（不带“（…）”用途后缀）。
    pub fn label(self) -> &'static str {
        match self {
            Self::XiaoBiaoSong => "小标宋",
            Self::FangSong => "仿宋",
            Self::HeiTi => "黑体",
            Self::KaiTi => "楷体",
            Self::SongTi => "宋体",
            Self::ExtB => "扩展 B 补充字体",
        }
    }

    /// 用途说明（界面标签行里展示）。
    pub fn usage(self) -> &'static str {
        match self {
            Self::XiaoBiaoSong => "公文标题（必填）",
            Self::FangSong => "正文与落款（必填）",
            Self::HeiTi => "一级标题（必填）",
            Self::KaiTi => "二级标题（必填）",
            Self::SongTi => "页码（必填）",
            Self::ExtB => "只查缺字（可选）",
        }
    }

    /// 与 `dnx-font` 探测目标的一一对应（S5.9 §3.5：界面层只做映射）。
    pub fn from_target(target: FontTarget) -> Self {
        match target {
            FontTarget::XiaoBiaoSong => Self::XiaoBiaoSong,
            FontTarget::FangSong => Self::FangSong,
            FontTarget::HeiTi => Self::HeiTi,
            FontTarget::KaiTi => Self::KaiTi,
            FontTarget::SongTi => Self::SongTi,
            FontTarget::ExtB => Self::ExtB,
        }
    }

    /// 对应的探测目标。
    pub fn target(self) -> FontTarget {
        match self {
            Self::XiaoBiaoSong => FontTarget::XiaoBiaoSong,
            Self::FangSong => FontTarget::FangSong,
            Self::HeiTi => FontTarget::HeiTi,
            Self::KaiTi => FontTarget::KaiTi,
            Self::SongTi => FontTarget::SongTi,
            Self::ExtB => FontTarget::ExtB,
        }
    }

    fn from_config_slot(config: &FontConfig, self_val: Self) -> (&Path, Option<u32>) {
        match self_val {
            Self::XiaoBiaoSong => (
                &config.xiao_biao_song,
                config.face_indices.xiao_biao_song,
            ),
            Self::FangSong => (&config.fang_song, config.face_indices.fang_song),
            Self::HeiTi => (&config.hei_ti, config.face_indices.hei_ti),
            Self::KaiTi => (&config.kai_ti, config.face_indices.kai_ti),
            Self::SongTi => (&config.song_ti, config.face_indices.song_ti),
            Self::ExtB => match &config.ext_b {
                Some(p) => (p.as_path(), config.face_indices.ext_b),
                None => (Path::new(""), config.face_indices.ext_b),
            },
        }
    }
}

/// “填入检测结果”的统计摘要（S5.9 §3.3）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FillSummary {
    /// 填入严格口径的槽位数。
    pub filled_strict: usize,
    /// 填入替代（非严格口径）的槽位数。
    pub filled_alternative: usize,
    /// 当前已有可用路径、因而不覆盖的槽位数。
    pub skipped_available: usize,
    /// 当前为空或不可加载且没有探测候选的槽位数（保持原样）。
    pub no_candidate: usize,
}

/// 表单状态：六个路径文本 + 各槽选中的 face 索引 + 诊断列表。
///
/// 不预填任何默认路径（C-18）；只在没有现成配置时保留空字符串，有旧配置时读入旧路径
/// 供作者修改（不是替作者填默认）。
pub struct FontSetupForm {
    paths: [String; 6],
    selected_face: [u32; 6],
    face_lists: [Vec<String>; 6],
    probed_paths: [String; 6],
    /// 由探测填入的替代（非严格口径）路径标记；当前路径与标记一致时视为使用替代字体。
    non_strict_paths: [Option<String>; 6],
    /// “填入检测结果”后的提示文案（只改表单，不写盘）。
    pub fill_message: Option<String>,
    /// 验证结果区域文字（逐条一行，含角色与路径）。
    pub messages: Vec<String>,
    /// 最近一次验证是否通过。
    pub last_ok: bool,
}

impl FontSetupForm {
    /// 空白表单：所有路径为空，face 默认 0。
    pub fn empty() -> Self {
        Self {
            paths: Default::default(),
            selected_face: [0; 6],
            face_lists: Default::default(),
            probed_paths: Default::default(),
            non_strict_paths: Default::default(),
            fill_message: None,
            messages: Vec::new(),
            last_ok: false,
        }
    }

    /// 从已有 `fonts.toml` 预填（若 `fonts.toml` 存在且可解析）；解析不了则空白并附原因。
    pub fn from_config_file(fonts_toml: &Path) -> Self {
        let mut form = Self::empty();
        if let Ok(config) = load_font_config(fonts_toml) {
            form.load_from_config(&config);
        } else if fonts_toml.exists() {
            form.messages.push(format!(
                "已有字体配置文件 {} 无法解析，请重新填写并保存。",
                fonts_toml.display()
            ));
        }
        form
    }

    /// 由配置构造一个已填充的表单。
    pub fn load_from_config_form(config: &FontConfig) -> Self {
        let mut form = Self::empty();
        form.load_from_config(config);
        form
    }

    /// 用 `FontConfig` 填充表单字段（设置悬浮面板字体子页编辑现有配置时调用）。
    pub fn load_from_config(&mut self, config: &FontConfig) {
        self.non_strict_paths = Default::default();
        self.fill_message = None;
        for slot in Slot::ALL {
            let (path, idx) = Slot::from_config_slot(config, slot);
            let i = slot_index(slot);
            self.paths[i] = if slot == Slot::ExtB && config.ext_b.is_none() {
                String::new()
            } else {
                path.to_string_lossy().into_owned()
            };
            self.selected_face[i] = idx.unwrap_or(0);
        }
        self.refresh_face_lists(true);
    }

    /// 读取某槽当前路径文本。
    pub fn path_text(&self, slot: Slot) -> &str {
        &self.paths[slot_index(slot)]
    }

    /// 设置某槽路径文本（浏览对话框选中文件或测试填写时调用）。
    pub fn set_path_text(&mut self, slot: Slot, text: impl Into<String>) {
        let i = slot_index(slot);
        self.paths[i] = text.into();
        self.non_strict_paths[i] = None;
    }

    /// 某槽当前选中的 face 索引（测试与界面展示用）。
    pub fn selected_face(&self, slot: Slot) -> u32 {
        self.selected_face[slot_index(slot)]
    }

    /// 某槽最近一次探测到的 face 名称列表（测试用）。
    pub fn face_list(&self, slot: Slot) -> &[String] {
        &self.face_lists[slot_index(slot)]
    }

    /// 当前表单是否包含由探测填入的替代（非严格口径）字体。
    ///
    /// 只在当前路径仍等于填入时的替代路径时成立；作者改写路径后自动失效。
    pub fn uses_non_strict_font(&self) -> bool {
        !self.non_strict_slots().is_empty()
    }

    /// 当前处于替代（非严格口径）的槽位列表（按固定槽位顺序）。
    pub fn non_strict_slots(&self) -> Vec<Slot> {
        Slot::ALL
            .iter()
            .copied()
            .filter(|slot| {
                let i = slot_index(*slot);
                self.non_strict_paths[i]
                    .as_deref()
                    .is_some_and(|path| self.paths[i].trim() == path)
            })
            .collect()
    }

    /// “填入检测结果”（S5.9 §3.3）：只改表单，不写盘、不调用 `verify_and_save`。
    ///
    /// - 只处理当前为空或当前无法加载的槽位；当前路径非空且
    ///   `LoadedFont::open_index(path, current_face_index)` 成功时视为可用，不覆盖
    ///   （即使检测到更严格的字体）。
    /// - 空/不可加载时严格结果优先，没有严格结果才取替代候选并标记非严格。
    /// - 写入路径与 face 索引并清掉该槽旧的 face/探测缓存，让后续保存验证重新探测。
    /// - 没有候选的槽位保持原样，不猜、不借用其他槽位的字体。
    pub fn fill_from_detection(&mut self, report: &DetectionReport) -> FillSummary {
        let mut summary = FillSummary::default();
        for slot in Slot::ALL {
            let i = slot_index(slot);
            let current = self.paths[i].trim().to_owned();
            if !current.is_empty()
                && LoadedFont::open_index(Path::new(&current), self.selected_face[i]).is_ok()
            {
                summary.skipped_available += 1;
                continue;
            }
            let target = slot.target();
            let strict = report
                .matches
                .iter()
                .find(|font| font.target == target && font.strict);
            let alternative = report
                .matches
                .iter()
                .find(|font| font.target == target && !font.strict);
            let Some(chosen) = strict.or(alternative) else {
                summary.no_candidate += 1;
                continue;
            };
            let path = chosen.path.to_string_lossy().into_owned();
            self.paths[i] = path.clone();
            self.selected_face[i] = chosen.face_index;
            self.probed_paths[i].clear();
            self.face_lists[i].clear();
            if chosen.strict {
                self.non_strict_paths[i] = None;
                summary.filled_strict += 1;
            } else {
                self.non_strict_paths[i] = Some(path);
                summary.filled_alternative += 1;
            }
        }
        // 重新探测被改动槽位的 face 列表；selected_face 在文件范围内保持（TTC face 不丢失）。
        self.refresh_face_lists(false);

        let total = summary.filled_strict + summary.filled_alternative;
        let message = if total == 0 {
            if summary.skipped_available > 0 {
                "没有可填入的空缺槽位（已有可用路径不覆盖）。".to_owned()
            } else {
                "没有可填入的检测结果：未找到可用候选，槽位保持原样。".to_owned()
            }
        } else {
            let mut message = format!(
                "已填入 {total} 个槽位（严格 {}、替代 {}）",
                summary.filled_strict, summary.filled_alternative
            );
            if summary.skipped_available > 0 {
                message.push_str(&format!(
                    "，跳过 {} 个已有可用路径",
                    summary.skipped_available
                ));
            }
            if summary.filled_alternative > 0 {
                message.push_str("；当前包含非严格口径字体，请确认后再点“保存”");
            } else {
                message.push_str("；请检查后点“保存”");
            }
            message.push('。');
            message
        };
        self.fill_message = Some(message);
        summary
    }

    /// 构造 `FontConfig`；五个必填角色有空白时不构造，返回带角色与配置路径说明的错误。
    pub fn build_config(&self, config_path: &Path) -> Result<FontConfig, Vec<String>> {
        let mut errors = Vec::new();
        for (i, label) in required_labels() {
            if self.paths[i].trim().is_empty() {
                errors.push(format!(
                    "{label}：尚未填写字体文件路径（配置 {} 要求五个角色齐全）",
                    config_path.display()
                ));
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }

        let ext_text = self.paths[5].trim();
        let mut indices = FontFaceIndices::default();
        for slot in Slot::ALL {
            let face = self.selected_face[slot_index(slot)];
            // 索引 0 是默认值，写 None 让配置保持精简；非 0 写 Some(face)。
            let value = if face == 0 { None } else { Some(face) };
            match slot {
                Slot::XiaoBiaoSong => indices.xiao_biao_song = value,
                Slot::FangSong => indices.fang_song = value,
                Slot::HeiTi => indices.hei_ti = value,
                Slot::KaiTi => indices.kai_ti = value,
                Slot::SongTi => indices.song_ti = value,
                Slot::ExtB => indices.ext_b = value,
            }
        }

        Ok(FontConfig {
            xiao_biao_song: PathBuf::from(self.paths[0].trim()),
            fang_song: PathBuf::from(self.paths[1].trim()),
            hei_ti: PathBuf::from(self.paths[2].trim()),
            kai_ti: PathBuf::from(self.paths[3].trim()),
            song_ti: PathBuf::from(self.paths[4].trim()),
            ext_b: if ext_text.is_empty() {
                None
            } else {
                Some(PathBuf::from(ext_text))
            },
            face_indices: indices,
        })
    }

    /// 逐角色打开字体文件验证（每个结果都带角色名与路径），再做一次整套 `load_fonts`
    /// 确认六个槽组合无误。返回 `(消息列表, Option<FontConfig>)`：`Some` 表示全部通过
    /// 且配置可构造；不写任何文件。
    pub fn verify(&self, config_path: &Path) -> (Vec<String>, Option<FontConfig>) {
        let config = match self.build_config(config_path) {
            Ok(c) => c,
            Err(errs) => return (errs, None),
        };

        let mut messages = Vec::new();
        let mut all_ok = true;
        for slot in Slot::ALL {
            let (path, face) = Slot::from_config_slot(&config, slot);
            if slot == Slot::ExtB && config.ext_b.is_none() {
                messages.push("扩展 B 补充字体：未配置（可选，跳过）".to_owned());
                continue;
            }
            let idx = face.unwrap_or(0);
            match LoadedFont::open_index(path, idx) {
                Ok(font) => messages.push(format!(
                    "{}（{}）：通过，家族名 {}",
                    slot.label(),
                    path.display(),
                    font.family_name()
                )),
                Err(err) => {
                    all_ok = false;
                    messages.push(format!("{}（{}）：加载失败：{err}", slot.label(), path.display()));
                }
            }
        }

        if all_ok {
            if let Err(diags) = load_fonts(&config) {
                all_ok = false;
                for d in diags {
                    messages.push(format!("字体加载诊断（失败）：{}", d.message));
                }
            }
        }
        if all_ok {
            (messages, Some(config))
        } else {
            (messages, None)
        }
    }

    /// 保存按钮逻辑：先 `verify` → 有失败则更新消息、**不写盘**、返回 `None`；
    /// 全部通过才 `save_font_config` 原子写盘，返回 `Some(FontConfig)`。
    pub fn verify_and_save(&mut self, config_path: &Path) -> Option<FontConfig> {
        let (mut messages, config) = self.verify(config_path);
        let Some(config) = config else {
            messages.push("存在未通过验证的字体，配置未写盘，仍留在字体配置页。".to_owned());
            self.messages = messages;
            self.last_ok = false;
            return None;
        };
        if let Err(err) = save_font_config(config_path, &config) {
            messages.push(format!("字体配置写盘失败（{}）：{err}", config_path.display()));
            self.messages = messages;
            self.last_ok = false;
            return None;
        }
        self.messages = messages;
        self.last_ok = true;
        // 保存成功后旧的“填入检测结果 / 非严格口径，请确认后再点保存”提示已过期：
        // 配置已写盘并可加载，清掉以免继续要求再点“保存”。
        self.fill_message = None;
        self.non_strict_paths = Default::default();
        Some(config)
    }

    fn refresh_face_lists(&mut self, force: bool) {
        for slot in Slot::ALL {
            let i = slot_index(slot);
            let path_str = self.paths[i].trim().to_owned();
            if !force && self.probed_paths[i] == path_str {
                continue;
            }
            self.probed_paths[i] = path_str.clone();
            let faces = if path_str.is_empty() {
                Vec::new()
            } else {
                LoadedFont::faces(Path::new(&path_str)).unwrap_or_default()
            };
            // 换文件后原 face 索引可能越界，收敛到新文件范围内。
            if faces.len() <= 1 || (self.selected_face[i] as usize) >= faces.len() {
                self.selected_face[i] = 0;
            }
            self.face_lists[i] = faces;
        }
    }

    /// 设置悬浮面板字体子页用的紧凑版式（S4.9 §3.1、S5.7 §3.4、S5.8 §3.5）：与
    /// `FontSetupForm` 共用同一套 `verify_and_save` / `load_fonts` 验证与消息，标签列
    /// 上下排布以适配面板内容区宽度。
    pub fn show_compact_form(
        &mut self,
        ui: &mut Ui<'_>,
        fonts_toml: &Path,
        tokens: &Tokens,
        key_prefix: &str,
        button_label: &str,
        saved_out: &mut bool,
    ) {
        self.show_form_inner(ui, fonts_toml, tokens, (key_prefix, button_label, saved_out), true);
    }

    fn show_form_inner(
        &mut self,
        ui: &mut Ui<'_>,
        fonts_toml: &Path,
        tokens: &Tokens,
        action: (&str, &str, &mut bool),
        compact: bool,
    ) {
        let (key_prefix, button_label, saved_out) = action;
        self.refresh_face_lists(false);

        for slot in Slot::ALL {
            let i = slot_index(slot);
            if compact {
                // 固定两行：第一行是角色名与用途，第二行是路径输入框（有 face 下拉时并排右侧）。
                ui.column().w_fill().gap(SPACE_1).children(|ui| {
                    ui.row().w_fill().items_center().gap(SPACE_2).children(|ui| {
                        ui.text(slot.label()).text_size(TEXT_BODY).text_color(tokens.text);
                        ui.text(slot.usage()).text_size(TEXT_CAPTION).text_color(tokens.text_muted);
                    });
                    ui.row().w_fill().gap(SPACE_2).children(|ui| {
                        let aria = if slot == Slot::ExtB {
                            "扩展 B 字体路径".to_owned()
                        } else {
                            format!("{}字体路径", slot.label())
                        };
                        ui.text_input(&mut self.paths[i])
                            .aria_label(aria)
                            .placeholder(slot.usage())
                            .w_fill()
                            .h(CONTROL_HEIGHT);
                        if ui.button("浏览…").w(76.0).clicked() {
                            ui.show_file_dialog(
                                format!("{key_prefix}-browse-{}", slot.key()),
                                FileDialog::open_file()
                                    .title(format!("选择{}字体文件", slot.label()))
                                    .filter("字体文件", &["ttf", "ttc", "otf", "otc"]),
                            );
                        }
                    });
                    // 集合文件（多于一个 face）才显示 face 索引下拉，与输入框错行但限宽避免拥挤。
                    if self.face_lists[i].len() > 1 {
                        let options: Vec<(u32, String)> = self.face_lists[i]
                            .iter()
                            .enumerate()
                            .map(|(idx, name)| {
                                (u32::try_from(idx).unwrap_or(0), format!("{idx}：{name}"))
                            })
                            .collect();
                        ui.select(&mut self.selected_face[i], &options).w(220.0);
                    }
                });

                let dialog_key = format!("{key_prefix}-browse-{}", slot.key());
                if let Some(paths) = ui.file_dialog_result(dialog_key.as_str())
                    && let Some(first) = paths.first()
                {
                    self.paths[i] = first.to_string_lossy().into_owned();
                    self.non_strict_paths[i] = None;
                }
                continue;
            }

            ui.row()
                .w_fill()
                .p(SPACE_2)
                .rounded(RADIUS_MD)
                .bg(tokens.surface)
                .gap(SPACE_3)
                .items_center()
                .children(|ui| {
                    ui.column()
                        .w(FONT_LABEL_WIDTH)
                        .gap(SPACE_1)
                        .children(|ui| {
                            ui.text(slot.label()).text_size(TEXT_BODY).text_color(tokens.text);
                            ui.text(slot.usage()).text_size(TEXT_CAPTION).text_color(tokens.text_muted);
                        });

                    ui.row()
                        .w_fill()
                        .gap(SPACE_2)
                        .items_center()
                        .children(|ui| {
                            ui.text_input(&mut self.paths[i])
                                .w_fill()
                                .h(CONTROL_HEIGHT);

                            if ui.button("浏览…").clicked() {
                                ui.show_file_dialog(
                                    format!("{key_prefix}-browse-{}", slot.key()),
                                    FileDialog::open_file()
                                        .title(format!("选择{}字体文件", slot.label()))
                                        .filter("字体文件", &["ttf", "ttc", "otf", "otc"]),
                                );
                            }

                            // 集合文件（多于一个 face）才显示 face 索引下拉。
                            if self.face_lists[i].len() > 1 {
                                let options: Vec<(u32, String)> = self.face_lists[i]
                                    .iter()
                                    .enumerate()
                                    .map(|(idx, name)| {
                                        (u32::try_from(idx).unwrap_or(0), format!("{idx}：{name}"))
                                    })
                                    .collect();
                                ui.select(&mut self.selected_face[i], &options)
                                    .w(FACE_SELECT_WIDTH);
                            }
                        });
                });

            let dialog_key = format!("{key_prefix}-browse-{}", slot.key());
            if let Some(paths) = ui.file_dialog_result(dialog_key.as_str()) {
                if let Some(first) = paths.first() {
                    self.paths[i] = first.to_string_lossy().into_owned();
                    self.non_strict_paths[i] = None;
                }
            }
        }

        ui.row()
            .w_fill()
            .pt(SPACE_1)
            .gap(SPACE_3)
            .children(|ui| {
                if ui.button(button_label).primary().clicked() {
                    if let Some(_config) = self.verify_and_save(fonts_toml) {
                        *saved_out = true;
                    }
                }
            });

        if !self.messages.is_empty() {
            ui.column()
                .w_fill()
                .p(SPACE_3)
                .rounded(RADIUS_MD)
                .bg(tokens.surface_alt)
                .gap(SPACE_1)
                .children(|ui| {
                    ui.text("验证结果").text_size(TEXT_SECTION).text_color(tokens.text);
                    for m in &self.messages {
                        let c = if m.contains("加载失败")
                            || m.contains("尚未填写")
                            || m.contains("写盘失败")
                            || m.contains("未写盘")
                            || m.contains("无法解析")
                            || m.starts_with("字体加载诊断")
                        {
                            tokens.error
                        } else if m.contains("未配置") {
                            tokens.text_muted
                        } else {
                            tokens.success
                        };
                        ui.text(m.as_str()).text_size(TEXT_CAPTION).text_color(c);
                    }
                });
        }
    }
}

/// 顶栏常驻字体提示（S5.8 §3.5）：字体不可用时显示紧凑按钮“字体未配置”/“字体配置异常”，
/// 点击返回 `true`（由顶层打开设置 → 字体）。字体可用时不渲染任何内容（返回 `false`）。
pub fn font_issue_badge(ui: &mut Ui<'_>, font_issue: Option<&FontIssue>) -> bool {
    let Some(issue) = font_issue else {
        return false;
    };
    let label = issue.badge_text();
    ui.button(label)
        .small()
        .aria_label(label)
        .tooltip("打开设置 → 字体")
        .clicked()
}

fn slot_index(slot: Slot) -> usize {
    Slot::ALL
        .iter()
        .position(|s| *s == slot)
        .expect("Slot::ALL 包含全部槽")
}

fn required_labels() -> [(usize, &'static str); 5] {
    [
        (0, "小标宋"),
        (1, "仿宋"),
        (2, "黑体"),
        (3, "楷体"),
        (4, "宋体"),
    ]
}
