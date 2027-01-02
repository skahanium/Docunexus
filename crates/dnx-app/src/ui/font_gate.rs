//! 字体配置表单与首次启动门禁页（《界面与交互规范》§7、C-18 / C-19 / C-64）。
//!
//! 表单做成独立组件 [`FontSetupForm`]，门禁页用 `show_form`；S5.7 设置悬浮面板字体子页用 `show_compact_form` 复用。
//! 六个槽按固定顺序排列；只在字体文件是含多个 face 的集合时显示 face 下拉。

use std::path::{Path, PathBuf};

use cpui::{FileDialog, Ui};
use dnx_doc::{load_font_config, load_fonts, save_font_config};
use dnx_font::{FontConfig, FontFaceIndices, LoadedFont};

use super::theme::{
    CONTROL_HEIGHT, FACE_SELECT_WIDTH, FONT_LABEL_WIDTH, RADIUS_MD, SPACE_1, SPACE_2, SPACE_3, SPACE_4,
    TEXT_BODY, TEXT_CAPTION, TEXT_META, TEXT_SECTION, TEXT_TITLE, Tokens, UiFonts,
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

/// 表单状态：六个路径文本 + 各槽选中的 face 索引 + 诊断列表。
///
/// 不预填任何默认路径（C-18）；只在没有现成配置时保留空字符串，有旧配置时读入旧路径
/// 供作者修改（不是替作者填默认）。
pub struct FontSetupForm {
    paths: [String; 6],
    selected_face: [u32; 6],
    face_lists: [Vec<String>; 6],
    probed_paths: [String; 6],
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

    /// 用 `FontConfig` 填充表单字段（门禁页与设置悬浮面板字体子页编辑现有配置时也调用）。
    pub fn load_from_config(&mut self, config: &FontConfig) {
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
        self.paths[slot_index(slot)] = text.into();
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

    /// 渲染完整门禁页（铺满窗口可纵向滚动：最小窗口 600 高或验证失败消息较多时仍可看到
    /// 全部字段与验证结果；800 高首屏即可看到全部输入与保存按钮）。
    pub fn show_gate(
        &mut self,
        ui: &mut Ui<'_>,
        fonts_toml: &Path,
        tokens: &Tokens,
        ui_fonts: UiFonts,
    ) -> bool {
        let mut saved = false;
        ui.scroll()
            .w_fill()
            .h_fill()
            .bg(tokens.bg_window)
            .children(|ui| {
                ui.column()
                    .w_fill()
                    .p(SPACE_4)
                    .gap(SPACE_2)
                    .children(|ui| {
                        ui.text("配置公文字体")
                            .text_size(TEXT_TITLE)
                            .text_color(tokens.text)
                            .font(ui_fonts.display);
                        ui.text(
                            "Docunexus 不内置、也不分发公文字体（C-18）。首次使用必须配置五个排版角色对应的本机字体文件，全部验证通过后才能进入项目。",
                        )
                        .text_size(TEXT_META)
                        .text_color(tokens.text);
                        ui.text(
                            "用途：小标宋—标题；仿宋—正文与落款；黑体—一级标题；楷体—二级标题；宋体—页码；扩展 B 只参与缺字判定。",
                        )
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);
                        ui.text(
                            "示例提示（GB/T 严格口径，仅作参考、不替你填入）：方正小标宋简体.ttf / 仿宋_GB2312.ttf / simhei.ttf / 楷体_GB2312.ttf / simsun.ttc（系统或当前用户 Fonts 目录）。",
                        )
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);

                        self.show_form(ui, fonts_toml, tokens, "font-gate", "保存并继续", &mut saved);
                    });
            });
        saved
    }

    /// 可复用的表单主体（S4.1 门禁页原样调用，按钮文字传“保存并继续”）。
    pub fn show_form(
        &mut self,
        ui: &mut Ui<'_>,
        fonts_toml: &Path,
        tokens: &Tokens,
        key_prefix: &str,
        button_label: &str,
        saved_out: &mut bool,
    ) {
        self.show_form_inner(ui, fonts_toml, tokens, (key_prefix, button_label, saved_out), false);
    }

    /// 设置悬浮面板字体子页用的紧凑版式（S4.9 §3.1、S5.7 §3.4）：与门禁页**同一个
    /// `FontSetupForm` 实例**、同一套 `verify_and_save` / `load_fonts` 验证与消息，只把标签列
    /// 改为上下排布以适配面板内容区宽度。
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
