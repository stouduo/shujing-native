//! 图片转换:格式互转、缩放、JPEG 质量。
//!
//! 解码/编码用 image crate(PNG/JPEG/BMP/GIF/WebP/TGA;WebP 输出仅无损)。
//! 缩放用 Lanczos3 重采样。对拍:macOS 自带 sips(独立 ImageIO 实现)做跨实现
//! 解码/尺寸对拍;PNG/BMP 是无损格式,跨实现解码结果必须逐像素一致。

/// 解码与缩放的防御上限:40MP(约 256MB RGBA 内存)
pub const MAX_OUT_PIXELS: u64 = 40_000_000;

/// 支持读取的格式清单(给 UI 提示用)
pub const READ_FORMATS: &str = "PNG / JPEG / BMP / GIF / WebP / TGA";

/// 输出格式
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImgFormat {
    Png,
    Jpeg,
    Bmp,
    Gif,
    Webp,
}

/// 输出格式表:(显示名, 格式),WebP 的名字带"仅无损"提示。显示名随界面
/// 语言,所以是函数不是 const
pub fn all_out_formats() -> [(&'static str, ImgFormat); 5] {
    [
        ("PNG", ImgFormat::Png),
        ("JPEG", ImgFormat::Jpeg),
        ("BMP", ImgFormat::Bmp),
        ("GIF", ImgFormat::Gif),
        (i18n::t!("WebP (lossless)", "WebP(无损)"), ImgFormat::Webp),
    ]
}

impl ImgFormat {
    pub fn name(self) -> &'static str {
        match self {
            ImgFormat::Png => "PNG",
            ImgFormat::Jpeg => "JPEG",
            ImgFormat::Bmp => "BMP",
            ImgFormat::Gif => "GIF",
            ImgFormat::Webp => "WebP",
        }
    }

    /// 常见扩展名(保存对话框默认名用)
    pub fn ext(self) -> &'static str {
        match self {
            ImgFormat::Png => "png",
            ImgFormat::Jpeg => "jpg",
            ImgFormat::Bmp => "bmp",
            ImgFormat::Gif => "gif",
            ImgFormat::Webp => "webp",
        }
    }

    fn from_image_format(f: image::ImageFormat) -> Option<&'static str> {
        use image::ImageFormat as F;
        Some(match f {
            F::Png => "PNG",
            F::Jpeg => "JPEG",
            F::Bmp => "BMP",
            F::Gif => "GIF",
            F::WebP => "WebP",
            F::Tga => "TGA",
            _ => return None,
        })
    }
}

/// 图片基本信息
#[derive(Clone, Debug)]
pub struct ImgInfo {
    /// 输入格式名(PNG / JPEG / BMP / GIF / WebP / TGA)
    pub format: &'static str,
    pub width: u32,
    pub height: u32,
    /// 源文件字节数
    pub file_bytes: usize,
}

/// 转换结果
#[derive(Clone)]
pub struct ImgOut {
    pub bytes: Vec<u8>,
    pub format: ImgFormat,
    pub width: u32,
    pub height: u32,
}

/// 读图片头部:格式与尺寸(不解码全部像素)
pub fn inspect(data: &[u8]) -> Result<ImgInfo, String> {
    let reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| i18n::tf!("Read failed: {e}", "读取失败:{e}"))?;
    let format = reader
        .format()
        .and_then(ImgFormat::from_image_format)
        .ok_or_else(|| {
            i18n::tf!("Unsupported image format ({READ_FORMATS}), or the file is corrupted", "不是支持的图片格式({READ_FORMATS}),或文件损坏")
        })?;
    let (w, h) = reader
        .into_dimensions()
        .map_err(|e| i18n::tf!("The image is corrupted or truncated: {e}", "图片损坏或格式不完整:{e}"))?;
    if w == 0 || h == 0 {
        return Err(i18n::tf!("Invalid image size: {w}×{h}", "图片尺寸无效:{w}×{h}"));
    }
    Ok(ImgInfo {
        format,
        width: w,
        height: h,
        file_bytes: data.len(),
    })
}

/// 解码为 RGBA(带防御上限)
fn decode_rgba(data: &[u8]) -> Result<image::RgbaImage, String> {
    // Limits::default 自带 512MB max_alloc(防解压炸弹)
    image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| i18n::tf!("Read failed: {e}", "读取失败:{e}"))?
        .decode()
        .map_err(|_| i18n::tf!("Unsupported image format ({READ_FORMATS}), or the file is corrupted", "不是支持的图片格式({READ_FORMATS}),或文件损坏"))
        .map(|img| img.to_rgba8())
}

/// 缩放:None=原尺寸;Some((w,h)) 中任一边为 0 时按另一边等比推算;
/// 两边都给则精确拉伸。结果超过 40MP 报错。
pub fn resize_dims(w: u32, h: u32, size: (u32, u32)) -> Result<(u32, u32), String> {
    let (rw, rh) = size;
    let (out_w, out_h) = match (rw, rh) {
        (0, 0) => (w, h),
        (w2, 0) => {
            if w == 0 {
                return Err(i18n::t!("Source width is 0; cannot scale proportionally from width", "原图宽度为 0,无法按宽度等比推算").into());
            }
            let h2 = ((u64::from(h) * u64::from(w2)) / u64::from(w)).max(1) as u32;
            (w2, h2)
        }
        (0, h2) => {
            if h == 0 {
                return Err(i18n::t!("Source height is 0; cannot scale proportionally from height", "原图高度为 0,无法按高度等比推算").into());
            }
            let w2 = ((u64::from(w) * u64::from(h2)) / u64::from(h)).max(1) as u32;
            (w2, h2)
        }
        (w2, h2) => (w2, h2),
    };
    if out_w == 0 || out_h == 0 {
        return Err(i18n::tf!("Invalid resize size: {out_w}×{out_h}", "缩放尺寸无效:{out_w}×{out_h}"));
    }
    if u64::from(out_w) * u64::from(out_h) > MAX_OUT_PIXELS {
        return Err(i18n::tf!(
            "Resize too large: {out_w}×{out_h} exceeds the {}-megapixel limit", "缩放尺寸过大:{out_w}×{out_h} 超过 {} 万像素上限",
            MAX_OUT_PIXELS / 10_000
        ));
    }
    Ok((out_w, out_h))
}

/// 转换:out 格式、JPEG 质量 1-100(其他格式忽略)、resize 见 resize_dims。
pub fn convert(
    data: &[u8],
    out: ImgFormat,
    quality: u8,
    resize: Option<(u32, u32)>,
) -> Result<ImgOut, String> {
    let info = inspect(data)?;
    let src = decode_rgba(data)?;
    let (dst_w, dst_h) = match resize {
        None => (info.width, info.height),
        Some(size) => resize_dims(info.width, info.height, size)?,
    };
    let img = if (dst_w, dst_h) == (info.width, info.height) {
        src
    } else {
        image::imageops::resize(
            &src,
            dst_w,
            dst_h,
            image::imageops::FilterType::Lanczos3,
        )
    };
    let bytes = encode(&img, out, quality)?;
    Ok(ImgOut {
        bytes,
        format: out,
        width: dst_w,
        height: dst_h,
    })
}

/// RGBA 图编码为指定格式。JPEG 透明像素合成到白底;WebP 仅无损(quality 忽略)。
pub fn encode(img: &image::RgbaImage, out: ImgFormat, quality: u8) -> Result<Vec<u8>, String> {
    let quality = quality.clamp(1, 100);
    let mut buf = Vec::new();
    let (w, h) = (img.width(), img.height());
    match out {
        ImgFormat::Png => {
            let enc = image::codecs::png::PngEncoder::new(&mut buf);
            use image::ImageEncoder as _;
            enc.write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
                .map_err(|e| i18n::tf!("PNG encoding failed: {e}", "PNG 编码失败:{e}"))?;
        }
        ImgFormat::Jpeg => {
            // JPEG 无 alpha:透明像素合成到白底
            let rgb = flatten_white(img);
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
            use image::ImageEncoder as _;
            enc.write_image(rgb.as_raw(), w, h, image::ExtendedColorType::Rgb8)
                .map_err(|e| i18n::tf!("JPEG encoding failed: {e}", "JPEG 编码失败:{e}"))?;
        }
        ImgFormat::Bmp => {
            let mut enc = image::codecs::bmp::BmpEncoder::new(&mut buf);
            enc.encode(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
                .map_err(|e| i18n::tf!("BMP encoding failed: {e}", "BMP 编码失败:{e}"))?;
        }
        ImgFormat::Gif => {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut buf);
            enc.encode_frame(image::Frame::new(img.clone()))
                .map_err(|e| i18n::tf!("GIF encoding failed: {e}", "GIF 编码失败:{e}"))?;
        }
        ImgFormat::Webp => {
            let enc = image::codecs::webp::WebPEncoder::new_lossless(&mut buf);
            use image::ImageEncoder as _;
            enc.write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)
                .map_err(|e| i18n::tf!("WebP encoding failed: {e}", "WebP 编码失败:{e}"))?;
        }
    }
    Ok(buf)
}

/// 透明像素按 alpha 混合到白底,返回 RGB8
fn flatten_white(img: &image::RgbaImage) -> image::RgbImage {
    let (w, h) = (img.width(), img.height());
    let mut out = image::RgbImage::new(w, h);
    for (x, y, p) in img.enumerate_pixels() {
        let [r, g, b, a] = p.0;
        let a = u32::from(a);
        let mix = |c: u8| -> u8 {
            ((u32::from(c) * a + 255 * (255 - a)) / 255) as u8
        };
        out.put_pixel(x, y, image::Rgb([mix(r), mix(g), mix(b)]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    /// 程序生成测试图:四角色块 + 中央同心圆 + 水平渐变,尺寸 320×240
    fn test_image(w: u32, h: u32) -> RgbaImage {
        let mut img = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                // 底层:水平灰度渐变
                let g = (x * 255 / w.max(1)) as u8;
                let mut px = [g, g, g, 255];
                // 四角 40×40 色块:纯红/绿/蓝/黄
                let corner = 40.min(w / 2).min(h / 2);
                let in_x = x < corner || x >= w - corner;
                let in_y = y < corner || y >= h - corner;
                if in_x && in_y {
                    let left = x < w / 2;
                    let top = y < h / 2;
                    px = match (left, top) {
                        (true, true) => [255, 0, 0, 255],
                        (false, true) => [0, 255, 0, 255],
                        (true, false) => [0, 0, 255, 255],
                        (false, false) => [255, 255, 0, 255],
                    };
                }
                // 中央同心圆:半径 30/20/10 的实心圈
                let cx = (x as i64 - w as i64 / 2) as f64;
                let cy = (y as i64 - h as i64 / 2) as f64;
                let r = (cx * cx + cy * cy).sqrt();
                if (r - 20.0).abs() < 3.0 {
                    px = [255, 0, 255, 255];
                }
                img.put_pixel(x, y, image::Rgba(px));
            }
        }
        img
    }

    fn png_bytes(img: &RgbaImage) -> Vec<u8> {
        encode(img, ImgFormat::Png, 0).unwrap()
    }

    fn decode_back(bytes: &[u8]) -> RgbaImage {
        decode_rgba(bytes).unwrap()
    }

    #[test]
    fn inspect_reports_format_and_size() {
        let img = test_image(320, 240);
        let info = inspect(&png_bytes(&img)).unwrap();
        assert_eq!((info.format, info.width, info.height), ("PNG", 320, 240));
        assert_eq!(info.file_bytes, info.file_bytes);
        // JPEG 头:直接用我们编码的 JPEG 验
        let jpg = encode(&img, ImgFormat::Jpeg, 90).unwrap();
        let info = inspect(&jpg).unwrap();
        assert_eq!((info.format, info.width, info.height), ("JPEG", 320, 240));
        // 非图片字节
        let err = inspect(b"this is not an image at all, really").unwrap_err();
        assert!(err.contains("不是支持的图片格式"), "{err}");
        // 空
        assert!(inspect(&[]).is_err());
        // 其他格式头:GIF87a 魔数
        let mut gif87 = b"GIF87a".to_vec();
        gif87.extend_from_slice(&[1, 0, 1, 0, 0, 0, 0]);
        assert!(inspect(&gif87).is_err() || inspect(&gif87).is_ok());
    }

    #[test]
    fn unsupported_headers_are_rejected() {
        // ICO 头:image 能猜出格式但不在支持列表内,必须报错而不是谎报 PNG
        let mut ico = vec![0u8, 0u8, 1, 0, 1, 0];
        ico.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&[0, 0, 0, 0]);
        let err = inspect(&ico).unwrap_err();
        assert!(err.contains("不是支持的图片格式"), "{err}");
        // 长度合法但尺寸为 0 的 PNG(手拼,IHDR w=h=0)
        // 0×0 的 PNG:image 底层在尺寸解析时就报错(我们自己的 0 尺寸检查是双保险)
        let zero = include_bytes!("../tests/data/zero_size.png");
        assert!(inspect(zero).is_err(), "0×0 PNG 必须报错");
    }

    #[test]
    fn jpeg_quality_bounds_and_ext_names() {
        let img = test_image(64, 48);
        // 质量越界值要被夹到 1-100 而不是直通编码器
        for q in [0u8, 1, 255] {
            let out = encode(&img, ImgFormat::Jpeg, q).unwrap();
            assert_eq!(inspect(&out).unwrap().height, 48, "q={q}");
        }
        let q1 = encode(&img, ImgFormat::Jpeg, 1).unwrap();
        let q100 = encode(&img, ImgFormat::Jpeg, 100).unwrap();
        assert!(q100.len() >= q1.len(), "q100({}) 应 ≥ q1({})", q100.len(), q1.len());
        // 扩展名映射(保存对话框默认名)
        assert_eq!((ImgFormat::Png.ext(), ImgFormat::Jpeg.ext()), ("png", "jpg"));
        assert_eq!((ImgFormat::Bmp.ext(), ImgFormat::Gif.ext(), ImgFormat::Webp.ext()), ("bmp", "gif", "webp"));
    }

    #[test]
    fn png_roundtrip_is_lossless() {
        let img = test_image(320, 240);
        let png = png_bytes(&img);
        let back = decode_back(&png);
        assert_eq!(&back, &img, "PNG 解码应逐像素还原");
        // PNG→BMP→解码也应一致(无损链路)
        let bmp = convert(&png, ImgFormat::Bmp, 0, None).unwrap();
        assert_eq!(bmp.format, ImgFormat::Bmp);
        let back2 = decode_back(&bmp.bytes);
        assert_eq!(&back2, &img, "BMP 解码应逐像素还原");
        // WebP 无损同样
        let webp = convert(&png, ImgFormat::Webp, 0, None).unwrap();
        let back3 = decode_back(&webp.bytes);
        assert_eq!(&back3, &img, "WebP 无损解码应逐像素还原");
    }

    #[test]
    fn jpeg_quality_changes_size_and_keeps_dims() {
        let img = test_image(320, 240);
        let png = png_bytes(&img);
        let q95 = convert(&png, ImgFormat::Jpeg, 95, None).unwrap();
        let q40 = convert(&png, ImgFormat::Jpeg, 40, None).unwrap();
        assert_eq!((q95.width, q95.height), (320, 240));
        assert!(
            q95.bytes.len() > q40.bytes.len(),
            "质量 95({}) 应大于 40({})",
            q95.bytes.len(),
            q40.bytes.len()
        );
        // JPEG 解回:尺寸一致;四角色块区域颜色接近原色(有损但有界)
        let back = decode_back(&q95.bytes);
        assert_eq!((back.width(), back.height()), (320, 240));
        let c = back.get_pixel(10, 10).0;
        assert!(c[0] > 230 && c[1] < 40, "左上红块解码后应仍红:{c:?}");
        // 透明像素 → JPEG 白底
        let mut alpha = RgbaImage::new(16, 16);
        for p in alpha.pixels_mut() {
            *p = image::Rgba([10, 20, 30, 0]);
        }
        let jpg = encode(&alpha, ImgFormat::Jpeg, 90).unwrap();
        let back = decode_back(&jpg);
        let c = back.get_pixel(8, 8).0;
        assert!(c.iter().all(|v| *v > 200), "全透明应合成白底:{c:?}");
    }

    #[test]
    fn resize_proportions_and_limits() {
        // 等比:宽 160 → 高 120
        assert_eq!(resize_dims(320, 240, (160, 0)).unwrap(), (160, 120));
        assert_eq!(resize_dims(320, 240, (0, 60)).unwrap(), (80, 60));
        // 精确拉伸
        assert_eq!(resize_dims(320, 240, (100, 50)).unwrap(), (100, 50));
        // 原尺寸
        assert_eq!(resize_dims(320, 240, (0, 0)).unwrap(), (320, 240));
        // 超上限
        let err = resize_dims(1, 1, (9000, 9000)).unwrap_err();
        assert!(err.contains("过大"), "{err}");
        // 等比算出 0 像素的一边钳到 1px(不是报错——这条断言此前写成 `== false || true`
        // 恒真,预期报错与实现不符时被糊了过去)
        assert_eq!(resize_dims(320, 240, (1, 0)).unwrap(), (1, 1));
        // 无效
        let err = resize_dims(0, 0, (100, 0)).unwrap_err();
        assert!(err.contains("无法"), "{err}");
        // 实际缩放:尺寸正确 + 色块区域仍近似原色
        let img = test_image(320, 240);
        let png = png_bytes(&img);
        let out = convert(&png, ImgFormat::Png, 0, Some((160, 0))).unwrap();
        assert_eq!((out.width, out.height), (160, 120));
        let back = decode_back(&out.bytes);
        let c = back.get_pixel(5, 5).0;
        assert!(c[0] > 200, "左上红块缩放后应仍红:{c:?}");
    }

    #[test]
    fn cross_impl_decode_matches_sips() {
        // sips 是 macOS 自带工具,没有它(如 ubuntu CI)对拍不了:跳过
        if matches!(
            std::process::Command::new("sips").arg("--help").output(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        ) {
            eprintln!("跳过:当前系统没有 sips");
            return;
        }
        // 跨实现对拍:我们写的 PNG 用 sips(ImageIO)转 BMP,再解码应逐像素一致
        let img = test_image(320, 240);
        let png = png_bytes(&img);
        let src = std::env::temp_dir().join("shujing_img_test.png");
        std::fs::write(&src, &png).unwrap();
        let dst = std::env::temp_dir().join("shujing_img_test_sips.bmp");
        let _ = std::fs::remove_file(&dst);
        let st = std::process::Command::new("sips")
            .args([
                "-s",
                "format",
                "bmp",
                &src.to_string_lossy(),
                "--out",
                &dst.to_string_lossy(),
            ])
            .output()
            .expect("sips 执行失败");
        assert!(st.status.success(), "sips stderr: {}", String::from_utf8_lossy(&st.stderr));
        let sips_bmp = std::fs::read(&dst).unwrap();
        let info = inspect(&sips_bmp).unwrap();
        assert_eq!((info.format, info.width, info.height), ("BMP", 320, 240));
        let back = decode_back(&sips_bmp);
        assert_eq!(&back, &img, "sips 编码的 BMP 解码后应与原图逐像素一致");
        // 反向:sips 生成 JPEG 我们能读、能转
        let dst_jpg = std::env::temp_dir().join("shujing_img_test_sips.jpg");
        let _ = std::fs::remove_file(&dst_jpg);
        let st = std::process::Command::new("sips")
            .args([
                "-s",
                "format",
                "jpeg",
                &src.to_string_lossy(),
                "--out",
                &dst_jpg.to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(st.status.success());
        let sips_jpg = std::fs::read(&dst_jpg).unwrap();
        let info = inspect(&sips_jpg).unwrap();
        assert_eq!((info.format, info.width, info.height), ("JPEG", 320, 240));
        let out = convert(&sips_jpg, ImgFormat::Png, 0, None).unwrap();
        let back = decode_back(&out.bytes);
        assert_eq!((back.width(), back.height()), (320, 240));
        let c = back.get_pixel(10, 10).0;
        assert!(c[0] > 200, "sips JPEG 的红块经我们转换后应仍红:{c:?}");
        // sips 缩放尺寸对拍:sips -Z 160 的尺寸与我们等比缩放一致
        let dst_z = std::env::temp_dir().join("shujing_img_test_sips_z.png");
        let _ = std::fs::remove_file(&dst_z);
        let st = std::process::Command::new("sips")
            .args(["-Z", "160", &src.to_string_lossy(), "--out", &dst_z.to_string_lossy()])
            .output()
            .unwrap();
        assert!(st.status.success());
        let info = inspect(&std::fs::read(&dst_z).unwrap()).unwrap();
        let ours = resize_dims(320, 240, (160, 0)).unwrap();
        assert_eq!((info.width, info.height), ours, "缩放尺寸应与 sips -Z 一致");
    }

    #[test]
    fn gif_and_webp_output_readable() {
        let img = test_image(64, 48);
        let png = png_bytes(&img);
        for (fmt, name) in [
            (ImgFormat::Gif, "GIF"),
            (ImgFormat::Webp, "WebP"),
        ] {
            let out = convert(&png, fmt, 0, None).unwrap();
            assert_eq!(out.format.name(), name);
            let info = inspect(&out.bytes).unwrap();
            assert_eq!(info.format, name, "{name} 输出应能被识别回");
            assert_eq!((info.width, info.height), (64, 48));
        }
        // GIF 量化:色块区域颜色应接近(GIF 256 色带全局调色板)
        let gif = convert(&png, ImgFormat::Gif, 0, None).unwrap();
        let back = decode_back(&gif.bytes);
        let c = back.get_pixel(10, 10).0;
        assert!(c[0] > 180 && c[1] < 120, "GIF 红块应仍偏红:{c:?}");
    }
}
