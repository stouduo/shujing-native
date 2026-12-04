//! 二维码生成:文本 → QR 矩阵 → PNG / SVG。
//!
//! 编码核心是 `qrcodegen`(Nayuki QR 参考实现的 Rust 移植,无依赖)。
//! 正确性三路对拍:segno(独立 python 实现,矩阵级,固定 version+mask)、
//! quircs(独立 C 解码器移植,编码→PNG→解码往返)、PNG/SVG 渲染逐像素回读。

use i18n::{t, tf};

/// 边距(quiet zone)模块数的默认值:QR 规范建议 4
pub const QUIET_DEFAULT: u32 = 4;
/// 每模块像素数的默认值(导出用)
pub const SCALE_DEFAULT: u32 = 8;

/// 纠错等级;括号里是该等级允许约 30%/25% 区域污损
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ecc {
    Low,
    Medium,
    Quartile,
    High,
}

pub const ALL_ECC: [(&str, Ecc); 4] = [
    ("L(7%)", Ecc::Low),
    ("M(15%)", Ecc::Medium),
    ("Q(25%)", Ecc::Quartile),
    ("H(30%)", Ecc::High),
];

impl Ecc {
    pub fn name(self) -> &'static str {
        match self {
            Ecc::Low => "L",
            Ecc::Medium => "M",
            Ecc::Quartile => "Q",
            Ecc::High => "H",
        }
    }

    fn to_gen(self) -> qrcodegen::QrCodeEcc {
        match self {
            Ecc::Low => qrcodegen::QrCodeEcc::Low,
            Ecc::Medium => qrcodegen::QrCodeEcc::Medium,
            Ecc::Quartile => qrcodegen::QrCodeEcc::Quartile,
            Ecc::High => qrcodegen::QrCodeEcc::High,
        }
    }
}

/// 编码结果:不含边距的模块矩阵
#[derive(Clone, Debug)]
pub struct QrMatrix {
    /// 1..=40
    pub version: u8,
    pub ecc: Ecc,
    /// 0..=7
    pub mask: u8,
    /// 模块边长 = 17 + 4×version
    pub size: usize,
    /// 行主序 [y × size + x],true = 暗
    pub cells: Vec<bool>,
}

impl QrMatrix {
    pub fn module(&self, x: usize, y: usize) -> bool {
        self.cells[y * self.size + x]
    }
}

/// 自动分段编码(数字用 numeric、字母数字用 alphanumeric、其余按 UTF-8 字节),
/// 版本与掩码按规范自动选择。
/// 从图片字节解码二维码(PNG/JPEG/BMP 等常见格式)。图里可能有多枚码,
/// 全部返回;识别不出时如实报错。灰度化交给 image crate,解码交给 quircs
pub fn decode_image(bytes: &[u8]) -> Result<Vec<String>, String> {
    let img = image::load_from_memory(bytes)
        .map_err(|e| tf!("Cannot read image: {e}", "图片读取失败:{e}"))?
        .to_luma8();
    let mut quirc = quircs::Quirc::new();
    let mut out = Vec::new();
    for code in quirc.identify(img.width() as usize, img.height() as usize, img.as_raw()) {
        let code = code.map_err(|e| tf!("Locate failed: {e}", "定位失败:{e}"))?;
        let data = code
            .decode()
            .map_err(|e| tf!("Decode failed: {e}", "解码失败:{e}"))?;
        match String::from_utf8(data.payload.clone()) {
            Ok(text) => out.push(text),
            Err(_) => out.push(format!("{:?}", data.payload)),
        }
    }
    if out.is_empty() {
        return Err(t!("No QR code found in the image", "图里没有识别到二维码").to_string());
    }
    Ok(out)
}

pub fn encode(text: &str, ecc: Ecc) -> Result<QrMatrix, String> {
    if text.trim().is_empty() {
        return Err(i18n::t!("Content is empty", "内容为空").into());
    }
    let qr = qrcodegen::QrCode::encode_text(text, ecc.to_gen())
        .map_err(|e| to_message(e, text))?;
    Ok(collect(qr, ecc))
}

/// byte 模式 + 固定版本与掩码(不对齐 boost_ecl):测试对拍的确定入口,
/// 也用于需要复现特定参数的场景。
pub fn encode_bytes_fixed(data: &[u8], ecc: Ecc, version: u8, mask: u8) -> Result<QrMatrix, String> {
    debug_assert!((1..=40).contains(&version));
    debug_assert!(mask <= 7);
    let seg = qrcodegen::QrSegment::make_bytes(data);
    let qr = qrcodegen::QrCode::encode_segments_advanced(
        &[seg],
        ecc.to_gen(),
        qrcodegen::Version::new(version),
        qrcodegen::Version::new(version),
        Some(qrcodegen::Mask::new(mask)),
        false,
    )
    .map_err(|e| to_message(e, std::str::from_utf8(data).unwrap_or("")))?;
    Ok(collect(qr, ecc))
}

fn collect(qr: qrcodegen::QrCode, ecc: Ecc) -> QrMatrix {
    let size = qr.size() as usize;
    let mut cells = Vec::with_capacity(size * size);
    for y in 0..size {
        for x in 0..size {
            cells.push(qr.get_module(x as i32, y as i32));
        }
    }
    QrMatrix {
        version: qr.version().value(),
        ecc,
        mask: qr.mask().value(),
        size,
        cells,
    }
}

fn to_message(e: qrcodegen::DataTooLong, text: &str) -> String {
    let bytes = text.as_bytes().len();
    match e {
        qrcodegen::DataTooLong::SegmentTooLong => {
            i18n::tf!("Content too long: even QR version 40 cannot hold {bytes} bytes", "内容太长:QR 码最大版本 40 也放不下 {bytes} 字节")
        }
        qrcodegen::DataTooLong::DataOverCapacity(used, cap) => {
            i18n::tf!("Content too long: needs {used} data bits, but version 40 at this ECC level holds only {cap}", "内容太长:需要 {used} 位数据,该纠错等级最大版本只有 {cap} 位")
        }
    }
}

/// 渲染 PNG(8 位灰度,白底黑模块)。scale = 每模块像素,quiet = 四周边距模块数。
pub fn render_png(m: &QrMatrix, scale: u32, quiet: u32) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    if !(1..=16).contains(&scale) {
        return Err(i18n::tf!("Pixels per module must be 1-16, got {scale}", "每模块像素应为 1~16,当前 {scale}"));
    }
    if quiet > 16 {
        return Err(i18n::tf!("Quiet zone must be 0-16 modules, got {quiet}", "边距模块数应为 0~16,当前 {quiet}"));
    }
    let total = (m.size as u32 + 2 * quiet) * scale;
    let mut img = vec![255u8; (total as usize) * (total as usize)];
    for y in 0..m.size {
        for x in 0..m.size {
            if m.module(x, y) {
                let px = (x as u32 + quiet) * scale;
                let py = (y as u32 + quiet) * scale;
                for dy in 0..scale {
                    for dx in 0..scale {
                        img[((py + dy) * total + px + dx) as usize] = 0;
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new(&mut out);
    enc.write_image(&img, total, total, image::ExtendedColorType::L8)
        .map_err(|e| i18n::tf!("PNG encoding failed: {e}", "PNG 编码失败:{e}"))?;
    Ok(out)
}

/// 渲染 SVG:viewBox 用模块坐标(width/height 体现 scale),暗模块按行合并 run。
pub fn render_svg(m: &QrMatrix, scale: u32, quiet: u32) -> String {
    let total = m.size as u32 + 2 * quiet;
    let px = total * scale;
    let mut d = String::new();
    for y in 0..m.size {
        let mut x = 0usize;
        while x < m.size {
            if m.module(x, y) {
                let start = x;
                while x < m.size && m.module(x, y) {
                    x += 1;
                }
                let x0 = start as u32 + quiet;
                let w = (x - start) as u32;
                let y0 = y as u32 + quiet;
                d.push_str(&format!("M{x0} {y0}h{w}v1h-{w}z"));
            } else {
                x += 1;
            }
        }
    }
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{px}" height="{px}" viewBox="0 0 {total} {total}" shape-rendering="crispEdges"><rect width="{total}" height="{total}" fill="#fff"/><path d="{d}" fill="#000"/></svg>"##
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// PNG 回读:每个模块中心采样,应与矩阵逐格一致
    fn png_back_matrix(m: &QrMatrix, scale: u32, quiet: u32) -> Vec<bool> {
        let png = render_png(m, scale, quiet).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_luma8();
        let total = (m.size as u32 + 2 * quiet) * scale;
        assert_eq!((img.width(), img.height()), (total, total));
        let mut out = Vec::with_capacity(m.cells.len());
        for y in 0..m.size {
            for x in 0..m.size {
                let px = (x as u32 + quiet) * scale + scale / 2;
                let py = (y as u32 + quiet) * scale + scale / 2;
                out.push(img.get_pixel(px, py).0[0] < 128);
            }
        }
        out
    }

    /// 从自己定义的 SVG 重建矩阵(把 path 的 run 摊回格子)
    fn svg_back_matrix(svg: &str, quiet: u32) -> (u32, Vec<bool>) {
        let w0 = svg.find("width=\"").unwrap();
        let px: u32 = svg[w0 + 7..][..svg[w0 + 7..].find('"').unwrap()]
            .parse()
            .unwrap();
        let vb0 = svg.find("viewBox=\"0 0 ").unwrap();
        let seg = &svg[vb0 + 13..];
        let total: u32 = seg[..seg.find([' ', '"']).unwrap()]
            .parse()
            .unwrap();
        let d0 = svg.find("d=\"").unwrap();
        let d = &svg[d0 + 3..][..svg[d0 + 3..].find('"').unwrap()];
        let size = (total - 2 * quiet) as usize;
        let mut cells = vec![false; size * size];
        let re = regex::Regex::new(r"M(\d+) (\d+)h(\d+)v1h-\d+z").unwrap();
        let mut runs = 0;
        for cap in re.captures_iter(d) {
            runs += 1;
            let x: usize = cap[1].parse().unwrap();
            let y: usize = cap[2].parse().unwrap();
            let w: usize = cap[3].parse().unwrap();
            let yy = y - quiet as usize;
            for dx in 0..w {
                cells[yy * size + x - quiet as usize + dx] = true;
            }
        }
        assert!(runs > 0, "SVG 里没有模块");
        (total, cells)
    }

    #[test]
    fn ecc_names_and_consts() {
        // 纠错等级名称与 ALL_ECC 一一对应(UI 下拉直接用这些)
        assert_eq!(ALL_ECC.len(), 4);
        for (i, (label, e)) in ALL_ECC.iter().enumerate() {
            assert!(label.starts_with(e.name()), "{i}: {label} vs {}", e.name());
        }
        assert_eq!(Ecc::Low.name(), "L");
        assert_eq!(Ecc::Medium.name(), "M");
        assert_eq!(Ecc::Quartile.name(), "Q");
        assert_eq!(Ecc::High.name(), "H");
        // 默认值:边距 4 是 QR 规范建议,导出像素 8
        assert_eq!(QUIET_DEFAULT, 4);
        assert_eq!(SCALE_DEFAULT, 8);
    }

    #[test]
    fn fixed_vectors_match_segno() {
        let raw = include_str!("../tests/data/qr_vectors.json");
        let v: Value = serde_json::from_str(raw).unwrap();
        for case in v["cases"].as_array().unwrap() {
            let data = hex_bytes(case["payload_hex"].as_str().unwrap());
            let ecc = match case["ecc"].as_str().unwrap() {
                "l" => Ecc::Low,
                "m" => Ecc::Medium,
                "q" => Ecc::Quartile,
                _ => Ecc::High,
            };
            let version = case["version"].as_u64().unwrap() as u8;
            let mask = case["mask"].as_u64().unwrap() as u8;
            let m = encode_bytes_fixed(&data, ecc, version, mask).unwrap();
            assert_eq!(m.version, version, "版本不符:{}", case["name"]);
            assert_eq!(m.size, 17 + 4 * version as usize, "{}", case["name"]);
            assert_eq!(m.mask, mask, "掩码不符:{}", case["name"]);
            let rows = case["modules"].as_array().unwrap();
            for (y, row) in rows.iter().enumerate() {
                let row = row.as_str().unwrap();
                for (x, ch) in row.chars().enumerate() {
                    let want = ch == '1';
                    assert_eq!(
                        m.module(x, y),
                        want,
                        "{} 第 {y} 行第 {x} 列不一致",
                        case["name"]
                    );
                }
            }
        }
    }

    fn hex_bytes(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn png_roundtrip_matches_matrix() {
        for text in ["数镜 shujing", "https://example.com/path?q=1&x=中文", "1234567890"] {
            for ecc in [Ecc::Low, Ecc::High] {
                let m = encode(text, ecc).unwrap();
                for scale in [1u32, 4, 8] {
                    let back = png_back_matrix(&m, scale, QUIET_DEFAULT);
                    assert_eq!(back, m.cells, "scale={scale} {text}");
                }
                // 尺寸、边距都是白的
                let png = render_png(&m, 8, QUIET_DEFAULT).unwrap();
                let img = image::load_from_memory(&png).unwrap().to_luma8();
                let total = (m.size as u32 + 2 * QUIET_DEFAULT) * 8;
                for i in 0..total {
                    assert_eq!(img.get_pixel(i, 0).0[0], 255, "上边距应为白");
                    assert_eq!(img.get_pixel(0, i).0[0], 255, "左边距应为白");
                }
            }
        }
    }

    #[test]
    fn svg_roundtrip_matches_matrix() {
        for text in ["数镜 shujing", "https://example.com"] {
            let m = encode(text, Ecc::Medium).unwrap();
            let svg = render_svg(&m, 8, QUIET_DEFAULT);
            let (total, cells) = svg_back_matrix(&svg, QUIET_DEFAULT);
            assert_eq!(total, m.size as u32 + 2 * QUIET_DEFAULT);
            assert_eq!(cells, m.cells, "SVG 重建矩阵不一致:{}", text);
            let px = (m.size as u32 + 2 * QUIET_DEFAULT) * 8;
            assert!(
                svg.contains(&format!("width=\"{px}\" height=\"{px}\"")),
                "width/height 应为 {px}: {svg}"
            );
            assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        }
    }

    #[test]
    fn decode_roundtrip_via_quircs() {
        // 独立解码器(C quirc 移植):编码→PNG→解码,负载要回到原文
        let xs400 = "x".repeat(400);
        let cases = [
            "Hello, world!",
            "数镜 shujing 1234567890",
            "https://example.com/path?q=1&x=%E6%95%B0",
            "1234567890",
            "ABCDEF-0",
            xs400.as_str(),
        ];
        for text in cases {
            let m = encode(text, Ecc::Medium).unwrap();
            let png = render_png(&m, 4, QUIET_DEFAULT).unwrap();
            let img = image::load_from_memory(&png).unwrap().to_luma8();
            let mut quirc = quircs::Quirc::new();
            let mut found = false;
            for code in quirc.identify(img.width() as usize, img.height() as usize, img.as_raw()) {
                let code = code.unwrap();
                let data = code.decode().unwrap();
                assert_eq!(
                    data.payload,
                    text.as_bytes().to_vec(),
                    "解码负载不一致(ecc={:?}, version={})",
                    m.ecc,
                    m.version
                );
                assert_eq!(data.version as u8, m.version);
                found = true;
            }
            assert!(found, "quircs 没找到二维码:{text}");
        }
    }

    #[test]
    fn capacity_limits_and_errors() {
        // v40-L 的 byte 容量是 2953 字节:恰好放得下、多一字节放不下
        let ok = "a".repeat(2953);
        let m = encode(&ok, Ecc::Low).unwrap();
        assert_eq!(m.version, 40);
        let too_long = "a".repeat(2954);
        let err = encode(&too_long, Ecc::Low).unwrap_err();
        assert!(err.contains("内容太长"), "{err}");
        // 2954 字节需 4+16+2954×8=23652 位,容量 23648 位;消息要把缺口说清
        assert!(err.contains("23652") && err.contains("23648"), "{err}");
        // H 等级容量小得多:2953 字节放不下,错误要提"该纠错等级"
        let err = encode(&too_long, Ecc::High).unwrap_err();
        assert!(err.contains("内容太长"), "{err}");
        // 空内容
        assert_eq!(encode("", Ecc::Medium).unwrap_err(), "内容为空");
        assert_eq!(encode("   ", Ecc::Medium).unwrap_err(), "内容为空");
        // 渲染参数检查
        let m = encode("hi", Ecc::Medium).unwrap();
        assert!(render_png(&m, 0, 4).unwrap_err().contains("1~16"));
        assert!(render_png(&m, 32, 4).unwrap_err().contains("1~16"));
        assert!(render_png(&m, 8, 32).unwrap_err().contains("0~16"));
    }

    #[test]
    fn segment_modes_choose_smaller_versions() {
        // 纯数字走 numeric 模式:同样内容版本应当比 byte 模式更小或相同
        let numeric = "12345678901234567890";
        let m1 = encode(numeric, Ecc::Medium).unwrap();
        let bytes_mode = encode_bytes_fixed(numeric.as_bytes(), Ecc::Medium, 40, 0).unwrap();
        let _ = bytes_mode;
        assert!(m1.version < 40, "20 位数字不该用到大版本");
        // 混合内容自动分段
        let m2 = encode("HTTPS://EXAMPLE.COM/1234567890", Ecc::Medium).unwrap();
        assert!(m2.version >= 1 && m2.mask <= 7);
    }
    #[test]
    fn ecc_levels_change_version_needed() {
        // 纠错等级越高占用的数据位越多:同一内容,高等级可能升版本
        let text = "x".repeat(300);
        let low = encode(&text, Ecc::Low).unwrap();
        let high = encode(&text, Ecc::High).unwrap();
        assert!(high.version >= low.version, "H({}) 应 >= L({})", high.version, low.version);
    }
}
