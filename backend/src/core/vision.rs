use anyhow::{anyhow, Result};
use image::{imageops::FilterType, GrayImage, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::Com::{CoIncrementMTAUsage, CoInitializeEx, COINIT_MULTITHREADED};

use crate::core::capture::crop_normalized_roi;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchResult {
    pub found: bool,
    pub score: f64,
    pub box_px: [u32; 4],
    pub center_px: [u32; 2],
    pub center_norm: [f64; 2],
    pub text: String,
}

impl MatchResult {
    pub fn not_found() -> Self {
        Self {
            found: false,
            score: 0.0,
            box_px: [0, 0, 0, 0],
            center_px: [0, 0],
            center_norm: [0.0, 0.0],
            text: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrItem {
    pub text: String,
    pub score: f64,
    pub box_px: [u32; 4],
    pub center_px: [u32; 2],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateMeta {
    pub ref_width: u32,
    pub ref_height: u32,
    #[serde(default)]
    pub roi: Option<[f64; 4]>,
    #[serde(default = "default_threshold")]
    pub threshold: f64,
}

fn default_threshold() -> f64 {
    0.80
}

impl Default for TemplateMeta {
    fn default() -> Self {
        Self {
            ref_width: 2560,
            ref_height: 1440,
            roi: None,
            threshold: 0.80,
        }
    }
}

pub type OcrFn = Arc<dyn Fn(&RgbaImage) -> Result<Vec<OcrItem>> + Send + Sync>;

const HUMAN_VERIFICATION_KEYWORDS: &[&str] = &[
    "安全验证",
    "人机验证",
    "拖动下方滑块",
    "完成拼图",
    "请完成安全验证",
    "点击验证",
    "行为验证",
];

pub struct VisionEngine {
    ocr_override: Option<OcrFn>,
}

impl Default for VisionEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl VisionEngine {
    pub fn new() -> Self {
        Self { ocr_override: None }
    }

    pub fn with_mock_ocr(ocr_fn: OcrFn) -> Self {
        Self {
            ocr_override: Some(ocr_fn),
        }
    }

    pub fn is_winrt_ocr_available() -> bool {
        init_com_mta();
        create_winrt_ocr_engine().is_ok()
    }

    pub fn ocr(&self, image: &RgbaImage, roi: Option<[f64; 4]>) -> Result<Vec<OcrItem>> {
        let (cropped, (ox, oy)) = crop_normalized_roi(image, roi);
        let mut items = if let Some(mock) = &self.ocr_override {
            mock(&cropped)?
        } else {
            run_winrt_ocr(&cropped)?
        };

        for item in &mut items {
            item.box_px[0] += ox;
            item.box_px[1] += oy;
            item.box_px[2] += ox;
            item.box_px[3] += oy;
            item.center_px[0] += ox;
            item.center_px[1] += oy;
        }
        Ok(items)
    }

    pub fn find_text(
        &self,
        image: &RgbaImage,
        patterns: &[String],
        roi: Option<[f64; 4]>,
        min_score: f64,
        match_mode: &str,
    ) -> Result<MatchResult> {
        let items = self.ocr(image, roi)?;
        let w = image.width().max(1) as f64;
        let h = image.height().max(1) as f64;
        let exact = match_mode.eq_ignore_ascii_case("exact");

        let normalized_patterns: Vec<String> = patterns
            .iter()
            .map(|p| normalize_text(p))
            .filter(|p| !p.is_empty())
            .collect();

        let mut best: Option<MatchResult> = None;
        for item in items {
            if item.score < min_score {
                continue;
            }
            let norm_item = normalize_text(&item.text);
            let matched = normalized_patterns.iter().any(|pat| {
                if exact {
                    norm_item == *pat
                } else {
                    norm_item.contains(pat.as_str())
                }
            });
            if matched {
                let cand = MatchResult {
                    found: true,
                    score: item.score,
                    box_px: item.box_px,
                    center_px: item.center_px,
                    center_norm: [
                        item.center_px[0] as f64 / w,
                        item.center_px[1] as f64 / h,
                    ],
                    text: item.text,
                };
                if best.as_ref().map(|b| cand.score > b.score).unwrap_or(true) {
                    best = Some(cand);
                }
            }
        }
        Ok(best.unwrap_or_else(MatchResult::not_found))
    }

    pub fn detect_human_verification(&self, image: &RgbaImage) -> Result<Option<String>> {
        let items = self.ocr(image, None)?;
        for item in items {
            let norm = normalize_text(&item.text);
            for kw in HUMAN_VERIFICATION_KEYWORDS {
                if norm.contains(kw) {
                    return Ok(Some((*kw).to_string()));
                }
            }
        }
        Ok(None)
    }

    pub fn find_template(
        &self,
        image: &RgbaImage,
        template_path: &Path,
        roi_override: Option<[f64; 4]>,
        threshold_override: Option<f64>,
    ) -> Result<MatchResult> {
        if !template_path.is_file() {
            return Err(anyhow!("模板文件不存在: {}", template_path.display()));
        }

        let meta = load_template_meta(template_path);
        let threshold = threshold_override.unwrap_or(meta.threshold);
        let roi = roi_override.or(meta.roi);

        let raw_tpl = image::open(template_path)?.to_rgba8();
        if raw_tpl.width() == 0 || raw_tpl.height() == 0 {
            return Ok(MatchResult::not_found());
        }
        let img_w = image.width().max(1);
        let img_h = image.height().max(1);

        let (search_img, (ox, oy)) = crop_normalized_roi(image, roi);
        let search_gray = rgba_to_luma(&search_img);
        let integral = IntegralImage::new(&search_gray);

        const EARLY_EXIT_SCORE: f64 = 0.95;
        const FINE_TUNE_TRIGGER_SCORE: f64 = 0.92;

        #[derive(Clone, Copy)]
        struct ScaleMatch {
            score: f64,
            x: u32,
            y: u32,
            width: u32,
            height: u32,
            scale: f64,
        }

        let mut tried_sizes: Vec<(u32, u32)> = Vec::new();
        let mut best: Option<ScaleMatch> = None;

        let mut eval_scale = |scale: f64, best: &mut Option<ScaleMatch>| {
            let new_w = ((raw_tpl.width() as f64) * scale).round().max(4.0) as u32;
            let new_h = ((raw_tpl.height() as f64) * scale).round().max(4.0) as u32;
            if new_w > search_img.width() || new_h > search_img.height() {
                return;
            }
            if tried_sizes.contains(&(new_w, new_h)) {
                return;
            }
            tried_sizes.push((new_w, new_h));

            let tpl_gray = if new_w == raw_tpl.width() && new_h == raw_tpl.height() {
                rgba_to_luma(&raw_tpl)
            } else {
                let resized = image::imageops::resize(&raw_tpl, new_w, new_h, FilterType::Triangle);
                rgba_to_luma(&resized)
            };
            let (score, bx, by) = integral.match_needle(&tpl_gray);
            if best.map(|b| score > b.score).unwrap_or(true) {
                *best = Some(ScaleMatch {
                    score,
                    x: bx,
                    y: by,
                    width: new_w,
                    height: new_h,
                    scale,
                });
            }
        };

        if meta.ref_width == 0
            || meta.ref_height == 0
            || (meta.ref_width == img_w && meta.ref_height == img_h)
        {
            eval_scale(1.0, &mut best);
        } else {
            let scale_x = img_w as f64 / meta.ref_width as f64;
            let scale_y = img_h as f64 / meta.ref_height as f64;

            // 16:9 ↔ 16:10 统一保持模板原始宽高比等比缩放，避免纵向拉伸掉分
            eval_scale(scale_x, &mut best);
            if (scale_x - scale_y).abs() > 1e-3 * scale_x.max(scale_y) {
                if best.map(|b| b.score).unwrap_or(0.0) < EARLY_EXIT_SCORE {
                    eval_scale(scale_y, &mut best);
                }
                if best.map(|b| b.score).unwrap_or(0.0) < EARLY_EXIT_SCORE {
                    eval_scale((scale_x * scale_y).sqrt(), &mut best);
                }
            }

            if let Some(m) = best {
                if m.score < FINE_TUNE_TRIGGER_SCORE {
                    for factor in [0.97_f64, 1.03_f64] {
                        if best.map(|b| b.score).unwrap_or(0.0) >= EARLY_EXIT_SCORE {
                            break;
                        }
                        eval_scale(m.scale * factor, &mut best);
                    }
                }
            }
        }

        let Some(matched) = best else {
            return Ok(MatchResult::not_found());
        };

        if matched.score < threshold {
            return Ok(MatchResult {
                found: false,
                score: matched.score,
                box_px: [0, 0, 0, 0],
                center_px: [0, 0],
                center_norm: [0.0, 0.0],
                text: String::new(),
            });
        }

        let x1 = ox + matched.x;
        let y1 = oy + matched.y;
        let x2 = x1 + matched.width;
        let y2 = y1 + matched.height;
        let cx = x1 + matched.width / 2;
        let cy = y1 + matched.height / 2;

        Ok(MatchResult {
            found: true,
            score: matched.score,
            box_px: [x1, y1, x2, y2],
            center_px: [cx, cy],
            center_norm: [cx as f64 / img_w as f64, cy as f64 / img_h as f64],
            text: template_path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
        })
    }
}

pub fn template_meta_path(template_path: &Path) -> PathBuf {
    template_path.with_extension("json")
}

pub fn load_template_meta(template_path: &Path) -> TemplateMeta {
    let meta_path = template_meta_path(template_path);
    if let Ok(content) = std::fs::read_to_string(&meta_path) {
        if let Ok(meta) = serde_json::from_str::<TemplateMeta>(&content) {
            return meta;
        }
    }
    TemplateMeta::default()
}

pub fn save_template_meta(template_path: &Path, meta: &TemplateMeta) -> Result<()> {
    let meta_path = template_meta_path(template_path);
    let json = serde_json::to_string_pretty(meta)?;
    std::fs::write(meta_path, json)?;
    Ok(())
}

fn normalize_text(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
}

fn rgba_to_luma(img: &RgbaImage) -> GrayImage {
    image::imageops::grayscale(img)
}

struct IntegralImage<'a> {
    haystack: &'a GrayImage,
    hw: usize,
    hh: usize,
    stride: usize,
    sum1: Vec<f64>,
    sum2: Vec<f64>,
}

impl<'a> IntegralImage<'a> {
    /// 构建搜索图的一阶和、二阶和积分图，供多尺度等比模板匹配复用。
    fn new(haystack: &'a GrayImage) -> Self {
        let hw = haystack.width() as usize;
        let hh = haystack.height() as usize;
        let stride = hw + 1;
        let h_raw = haystack.as_raw();
        let mut sum1 = vec![0.0f64; (hw + 1) * (hh + 1)];
        let mut sum2 = vec![0.0f64; (hw + 1) * (hh + 1)];
        for y in 0..hh {
            let mut row1 = 0.0f64;
            let mut row2 = 0.0f64;
            let base_in = y * hw;
            let base_out = (y + 1) * stride;
            let prev_out = y * stride;
            for x in 0..hw {
                let v = h_raw[base_in + x] as f64;
                row1 += v;
                row2 += v * v;
                sum1[base_out + x + 1] = sum1[prev_out + x + 1] + row1;
                sum2[base_out + x + 1] = sum2[prev_out + x + 1] + row2;
            }
        }
        Self {
            haystack,
            hw,
            hh,
            stride,
            sum1,
            sum2,
        }
    }

    fn match_needle(&self, needle: &GrayImage) -> (f64, u32, u32) {
        let nw = needle.width() as usize;
        let nh = needle.height() as usize;
        if self.hw < nw || self.hh < nh || nw == 0 || nh == 0 {
            return (0.0, 0, 0);
        }

        let n_count = (nw * nh) as f64;
        let n_raw = needle.as_raw();
        let mut n_mean = 0.0f64;
        for &p in n_raw {
            n_mean += p as f64;
        }
        n_mean /= n_count;

        let mut n_centered = vec![0.0f32; nw * nh];
        let mut n_energy = 0.0f64;
        for (i, &p) in n_raw.iter().enumerate() {
            let d = (p as f64) - n_mean;
            n_centered[i] = d as f32;
            n_energy += d * d;
        }
        if n_energy <= 1e-6 {
            return (0.0, 0, 0);
        }
        let n_norm = n_energy.sqrt();

        let h_raw = self.haystack.as_raw();
        let hw = self.hw;
        let stride = self.stride;
        let eval_at = |x: usize, y: usize| -> f64 {
            let s1 = self.sum1[(y + nh) * stride + (x + nw)]
                - self.sum1[y * stride + (x + nw)]
                - self.sum1[(y + nh) * stride + x]
                + self.sum1[y * stride + x];
            let s2 = self.sum2[(y + nh) * stride + (x + nw)]
                - self.sum2[y * stride + (x + nw)]
                - self.sum2[(y + nh) * stride + x]
                + self.sum2[y * stride + x];

            let var_sum = s2 - (s1 * s1) / n_count;
            if var_sum <= 1e-6 {
                return 0.0;
            }
            let h_norm = var_sum.sqrt();

            let mut dot = 0.0f64;
            for ny in 0..nh {
                let h_row = &h_raw[(y + ny) * hw + x..(y + ny) * hw + x + nw];
                let n_row = &n_centered[ny * nw..(ny + 1) * nw];
                let mut row_acc = 0.0f32;
                for nx in 0..nw {
                    row_acc += (h_row[nx] as f32) * n_row[nx];
                }
                dot += row_acc as f64;
            }
            (dot / (h_norm * n_norm)).clamp(-1.0, 1.0)
        };

        let max_x = hw - nw;
        let max_y = self.hh - nh;

        let step = if max_x > 160 && max_y > 160 && nw >= 12 && nh >= 12 {
            3
        } else if max_x > 60 && max_y > 60 {
            2
        } else {
            1
        };

        if step == 1 {
            let mut best_score = f64::NEG_INFINITY;
            let mut best_xy = (0u32, 0u32);
            for y in 0..=max_y {
                for x in 0..=max_x {
                    let s = eval_at(x, y);
                    if s > best_score {
                        best_score = s;
                        best_xy = (x as u32, y as u32);
                    }
                }
            }
            return (best_score.max(0.0), best_xy.0, best_xy.1);
        }

        // 粗搜收集前 8 个候选区域，随后局部精细搜索
        let mut candidates: Vec<(f64, usize, usize)> = Vec::new();
        for y in (0..=max_y).step_by(step) {
            for x in (0..=max_x).step_by(step) {
                let s = eval_at(x, y);
                candidates.push((s, x, y));
            }
        }
        candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        candidates.truncate(8);

        let mut best_score = f64::NEG_INFINITY;
        let mut best_xy = (0u32, 0u32);
        let pad = step + 1;
        for &(_, cx, cy) in &candidates {
            let x0 = cx.saturating_sub(pad);
            let y0 = cy.saturating_sub(pad);
            let x1 = (cx + pad).min(max_x);
            let y1 = (cy + pad).min(max_y);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let s = eval_at(x, y);
                    if s > best_score {
                        best_score = s;
                        best_xy = (x as u32, y as u32);
                    }
                }
            }
        }
        (best_score.max(0.0), best_xy.0, best_xy.1)
    }
}

/// 纯 Rust 快速 ZNCC（零均值归一化互相关）模板匹配：
/// 使用积分图 O(1) 计算搜索窗口局部方差，结合粗搜+精搜兼顾 2K 速度与精度。
pub fn zncc_match(haystack: &GrayImage, needle: &GrayImage) -> (f64, u32, u32) {
    let hw = haystack.width() as usize;
    let hh = haystack.height() as usize;
    let nw = needle.width() as usize;
    let nh = needle.height() as usize;
    if hw < nw || hh < nh || nw == 0 || nh == 0 {
        return (0.0, 0, 0);
    }
    IntegralImage::new(haystack).match_needle(needle)
}

fn init_com_mta() {
    static KEEP_MTA_ALIVE: std::sync::Once = std::sync::Once::new();
    KEEP_MTA_ALIVE.call_once(|| unsafe {
        let _ = CoIncrementMTAUsage();
    });
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn create_winrt_ocr_engine() -> Result<OcrEngine> {
    if let Ok(lang) = Language::CreateLanguage(&HSTRING::from("zh-Hans-CN")) {
        if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
            return Ok(engine);
        }
    }
    OcrEngine::TryCreateFromUserProfileLanguages()
        .map_err(|e| anyhow!("无法创建 Windows 原生 OCR 引擎 (zh-Hans-CN / 用户语言): {:?}", e))
}

fn run_winrt_ocr(image: &RgbaImage) -> Result<Vec<OcrItem>> {
    init_com_mta();
    let engine = create_winrt_ocr_engine()?;

    let w = image.width();
    let h = image.height();
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }

    // 转为 BGRA8 字节流
    let raw = image.as_raw();
    let mut bgra = Vec::with_capacity(raw.len());
    for px in raw.chunks_exact(4) {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(px[3]);
    }

    let writer = DataWriter::new()?;
    writer.WriteBytes(&bgra)?;
    let ibuf = writer.DetachBuffer()?;
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &ibuf,
        BitmapPixelFormat::Bgra8,
        w as i32,
        h as i32,
        BitmapAlphaMode::Premultiplied,
    )?;

    let ocr_result = engine.RecognizeAsync(&bitmap)?.get()?;
    let lines = ocr_result.Lines()?;
    let mut out = Vec::new();

    for i in 0..lines.Size()? {
        let line = lines.GetAt(i)?;
        let text = line.Text()?.to_string();
        let words = line.Words()?;
        let word_count = words.Size()?;
        if word_count == 0 {
            continue;
        }
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = 0.0f32;
        let mut max_y = 0.0f32;
        for j in 0..word_count {
            let word = words.GetAt(j)?;
            let r = word.BoundingRect()?;
            min_x = min_x.min(r.X);
            min_y = min_y.min(r.Y);
            max_x = max_x.max(r.X + r.Width);
            max_y = max_y.max(r.Y + r.Height);
        }
        let x1 = min_x.max(0.0).floor() as u32;
        let y1 = min_y.max(0.0).floor() as u32;
        let x2 = max_x.ceil() as u32;
        let y2 = max_y.ceil() as u32;
        let cx = (x1 + x2) / 2;
        let cy = (y1 + y2) / 2;
        out.push(OcrItem {
            text,
            score: 0.95, // WinRT OCR 原生输出不返回单行置信度，默认给予高置信度
            box_px: [x1, y1, x2, y2],
            center_px: [cx, cy],
        });
    }

    Ok(out)
}
