//! 国密 SM4(GB/T 32907-2016)分组加解密:ECB / CBC(PKCS#7 填充)与 CTR(流式,无填充)。
//!
//! 块密码本体是 RustCrypto 的 `sm4`(cipher 0.5 系,与依赖树里 russh 带入的
//! cipher/ctr 同系);CTR 的计数器用 `ctr` crate(128 位大端,与 OpenSSL 一致)。
//! ECB/CBC 的块链接与 PKCS#7 填充就地实现——逻辑只有十几行,正确性由两组
//! 独立基准保证:国标 GB/T 32907-2016 官方示例单块,以及 OpenSSL `enc -sm4-*`
//! 的输出(含填充的三种边界)。

use base64::Engine as _;
use cipher::{Block, BlockCipherDecrypt, BlockCipherEncrypt, Iv, Key, KeyInit, KeyIvInit, StreamCipher};
use sm4::Sm4;

/// SM4 分组与密钥长度(字节)
pub const BLOCK: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Ecb,
    Cbc,
    Ctr,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Ecb, Mode::Cbc, Mode::Ctr];

    pub fn name(self) -> &'static str {
        match self {
            Mode::Ecb => "ECB",
            Mode::Cbc => "CBC",
            Mode::Ctr => "CTR",
        }
    }

    /// 是否需要 IV(CBC/CTR 需要,ECB 不用)
    pub fn needs_iv(self) -> bool {
        !matches!(self, Mode::Ecb)
    }

    /// 明文是否需要补齐到 16 字节整数倍(CTR 是流式,不补)
    pub fn pads(self) -> bool {
        !matches!(self, Mode::Ctr)
    }
}

/// 加密。ECB/CBC 输出恒为 16 字节整数倍;CTR 输出与明文等长
pub fn encrypt(
    mode: Mode,
    key: &[u8; BLOCK],
    iv: Option<&[u8; BLOCK]>,
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    let iv = need_iv(mode, iv)?;
    let cipher = Sm4::new(&Key::<Sm4>::from(*key));
    match mode {
        Mode::Ecb => {
            let mut data = pkcs7_pad(plaintext);
            for chunk in data.chunks_exact_mut(BLOCK) {
                run_block(&cipher, chunk, true);
            }
            Ok(data)
        }
        Mode::Cbc => {
            let mut data = pkcs7_pad(plaintext);
            let mut prev: [u8; BLOCK] = *iv;
            for chunk in data.chunks_exact_mut(BLOCK) {
                xor_into(chunk, &prev);
                run_block(&cipher, chunk, true);
                prev.copy_from_slice(chunk);
            }
            Ok(data)
        }
        Mode::Ctr => {
            let mut data = plaintext.to_vec();
            ctr_stream(key, iv).apply_keystream(&mut data);
            Ok(data)
        }
    }
}

/// 解密。ECB/CBC 要求密文是 16 字节的非零整数倍,并校验 PKCS#7 填充
pub fn decrypt(
    mode: Mode,
    key: &[u8; BLOCK],
    iv: Option<&[u8; BLOCK]>,
    ciphertext: &[u8],
) -> Result<Vec<u8>, String> {
    let iv = need_iv(mode, iv)?;
    let cipher = Sm4::new(&Key::<Sm4>::from(*key));
    match mode {
        Mode::Ecb => {
            let mut data = ciphertext.to_vec();
            check_blocks(mode, &data)?;
            for chunk in data.chunks_exact_mut(BLOCK) {
                run_block(&cipher, chunk, false);
            }
            pkcs7_unpad(data)
        }
        Mode::Cbc => {
            let mut data = ciphertext.to_vec();
            check_blocks(mode, &data)?;
            let mut prev: [u8; BLOCK] = *iv;
            for chunk in data.chunks_exact_mut(BLOCK) {
                // 先留一份密文块:解密后要用它去异或下一块
                let cur: [u8; BLOCK] = chunk.try_into().expect("块长恒为 16");
                run_block(&cipher, chunk, false);
                xor_into(chunk, &prev);
                prev = cur;
            }
            pkcs7_unpad(data)
        }
        Mode::Ctr => {
            let mut data = ciphertext.to_vec();
            ctr_stream(key, iv).apply_keystream(&mut data);
            Ok(data)
        }
    }
}

/// 16 字节的十六进制(大小写不敏感、容忍空白):密钥与 IV 的输入格式
pub fn parse_hex16(s: &str, what: &str) -> Result<[u8; BLOCK], String> {
    let bytes = decode_text(TextFmt::Hex, s)?;
    let len = bytes.len();
    bytes.try_into().map_err(|_| {
        i18n::tf!("{what} must be 16 bytes (32 hex chars), got {len} bytes", "{what}必须是 16 字节(32 个十六进制字符),实际 {len} 字节")
    })
}

/// 随机 16 字节,十六进制小写
pub fn random_hex16() -> String {
    use rand::RngCore as _;
    let mut b = [0u8; BLOCK];
    rand::thread_rng().fill_bytes(&mut b);
    encode_text(TextFmt::Hex, &b).expect("hex 编码不会失败")
}

/// 文本的字节表示。输入按它解读,输出按它编码
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFmt {
    Utf8,
    Hex,
    Base64,
}

/// 用户输入 → 字节。Hex 容忍空白、逗号/分号、0x 与 \\x 前缀(从代码里粘贴的写法);
/// Base64 容忍换行,标准与 URL-safe、带不带填充都收
pub fn decode_text(fmt: TextFmt, s: &str) -> Result<Vec<u8>, String> {
    match fmt {
        TextFmt::Utf8 => Ok(s.as_bytes().to_vec()),
        TextFmt::Hex => {
            let cleaned: String = s
                .chars()
                .filter(|c| !c.is_whitespace() && *c != ',' && *c != ';')
                .collect::<String>()
                .to_ascii_lowercase()
                .replace("0x", "")
                .replace("\\x", "");
            // len() 是字节数:按字节两两分组,不去切字符串——输入里混进中文等
            // 多字节字符时按字符下标切片会 panic
            if cleaned.len() % 2 != 0 {
                return Err(i18n::t!("Hex length must be even (two digits per byte)", "Hex 长度必须为偶数(每字节两位)").into());
            }
            cleaned
                .as_bytes()
                .chunks(2)
                .map(|pair| {
                    // 非 ASCII 字节的 to_digit 恒为 None:自然落到报错分支
                    let (hi, lo) = ((pair[0] as char).to_digit(16), (pair[1] as char).to_digit(16));
                    match (hi, lo) {
                        (Some(h), Some(l)) => Ok((h * 16 + l) as u8),
                        _ => Err(i18n::tf!("Hex contains an illegal character {:?}", "Hex 含非法字符 {:?}", String::from_utf8_lossy(pair))),
                    }
                })
                .collect()
        }
        TextFmt::Base64 => {
            let cleaned: String = s.chars().filter(|c| !c.is_whitespace()).collect();
            for engine in [
                &base64::engine::general_purpose::STANDARD,
                &base64::engine::general_purpose::STANDARD_NO_PAD,
                &base64::engine::general_purpose::URL_SAFE,
                &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            ] {
                if let Ok(v) = engine.decode(cleaned.as_bytes()) {
                    return Ok(v);
                }
            }
            Err(i18n::t!("Not valid Base64", "不是合法的 Base64").into())
        }
    }
}

/// 字节 → 文本。UTF-8 只在结果确实是合法 UTF-8 时可用
pub fn encode_text(fmt: TextFmt, bytes: &[u8]) -> Result<String, String> {
    match fmt {
        TextFmt::Utf8 => String::from_utf8(bytes.to_vec())
            .map_err(|_| i18n::t!("The result is not valid UTF-8 text (switch the output to Hex or Base64)", "结果不是合法的 UTF-8 文本(改用 Hex 或 Base64 输出)").to_string()),
        TextFmt::Hex => Ok(bytes.iter().map(|b| format!("{b:02x}")).collect()),
        TextFmt::Base64 => Ok(base64::engine::general_purpose::STANDARD.encode(bytes)),
    }
}

// ---------------------------------------------------------------- 内部

fn need_iv<'a>(mode: Mode, iv: Option<&'a [u8; BLOCK]>) -> Result<&'a [u8; BLOCK], String> {
    match (mode.needs_iv(), iv) {
        (true, None) => Err(i18n::tf!("{} mode needs a 16-byte IV", "{} 模式需要 16 字节 IV", mode.name())),
        (_, Some(iv)) => Ok(iv),
        (false, None) => Ok(&[0u8; BLOCK]),
    }
}

fn ctr_stream(key: &[u8; BLOCK], iv: &[u8; BLOCK]) -> ctr::Ctr128BE<Sm4> {
    // IV 的类型挂在 CTR 模式上(长度 = 块长),不在块密码上
    ctr::Ctr128BE::<Sm4>::new(
        &Key::<Sm4>::from(*key),
        &Iv::<ctr::Ctr128BE<Sm4>>::from(*iv),
    )
}

/// 就地加/解密一个 16 字节块
fn run_block(cipher: &Sm4, block: &mut [u8], enc: bool) {
    let arr: [u8; BLOCK] = block.try_into().expect("块长恒为 16");
    let mut b = Block::<Sm4>::from(arr);
    if enc {
        cipher.encrypt_block(&mut b);
    } else {
        cipher.decrypt_block(&mut b);
    }
    block.copy_from_slice(b.as_slice());
}

/// block ^= mask
fn xor_into(block: &mut [u8], mask: &[u8; BLOCK]) {
    for (b, m) in block.iter_mut().zip(mask.iter()) {
        *b ^= *m;
    }
}

fn check_blocks(mode: Mode, data: &[u8]) -> Result<(), String> {
    if data.is_empty() || data.len() % BLOCK != 0 {
        return Err(i18n::tf!(
            "{} ciphertext length must be a nonzero multiple of 16 bytes, got {} bytes", "{} 密文长度必须是 16 字节的非零整数倍,实际 {} 字节",
            mode.name(),
            data.len()
        ));
    }
    Ok(())
}

/// PKCS#7:恒补 1..16 字节(整块时再补一整块),填充值 = 填充长度
fn pkcs7_pad(data: &[u8]) -> Vec<u8> {
    let n = BLOCK - data.len() % BLOCK;
    let mut v = Vec::with_capacity(data.len() + n);
    v.extend_from_slice(data);
    v.extend(std::iter::repeat_n(n as u8, n));
    v
}

/// 去 PKCS#7 填充并校验:密钥/IV/模式不对时解出来的是乱码,
/// 填充字节几乎必然对不上——这时要报错,不能把乱码当明文交出去
fn pkcs7_unpad(mut data: Vec<u8>) -> Result<Vec<u8>, String> {
    let Some(&n) = data.last() else {
        return Err(i18n::t!("Ciphertext is empty", "密文为空").into());
    };
    let n = n as usize;
    let ok = (1..=BLOCK).contains(&n)
        && n <= data.len()
        && data[data.len() - n..].iter().all(|&b| b as usize == n);
    if !ok {
        return Err(i18n::t!("Unpadding failed: the ciphertext is corrupted, or the key/IV/mode is wrong", "去填充失败:密文损坏,或密钥/IV/模式不对").into());
    }
    data.truncate(data.len() - n);
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vectors() -> serde_json::Value {
        serde_json::from_str(include_str!("../tests/data/sm4_vectors.json")).unwrap()
    }

    fn hex16(s: &str) -> [u8; BLOCK] {
        let v: Vec<u8> = (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect();
        v.try_into().unwrap()
    }

    fn hex_bytes(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn mode_of(s: &str) -> Mode {
        match s {
            "ecb" => Mode::Ecb,
            "cbc" => Mode::Cbc,
            _ => Mode::Ctr,
        }
    }

    /// 国标 GB/T 32907-2016 官方示例:单块明文。
    /// 加密会再补一整块,所以只比第一块;解密取回原明文
    #[test]
    fn gb_standard_single_block() {
        let v = vectors()["gb"].clone();
        let key = hex16(v["key"].as_str().unwrap());
        let pt = hex_bytes(v["plaintext"].as_str().unwrap());
        let ct = hex_bytes(v["ciphertext"].as_str().unwrap());
        let got = encrypt(Mode::Ecb, &key, None, &pt).unwrap();
        assert_eq!(&got[..BLOCK], &ct[..], "首块密文应等于国标示例");
        assert_eq!(got.len(), 2 * BLOCK, "整块明文应再补一整块");
        assert_eq!(decrypt(Mode::Ecb, &key, None, &got).unwrap(), pt);
        // CBC 首块 = E(明文 ⊕ IV):IV 全零时与 ECB 首块相同,非零 IV 才不同;
        // 两种都能解回原文
        let zero = [0u8; BLOCK];
        let cbc0 = encrypt(Mode::Cbc, &key, Some(&zero), &pt).unwrap();
        assert_eq!(&cbc0[..BLOCK], &ct[..], "零 IV 下 CBC 首块应等于 ECB 首块");
        assert_eq!(decrypt(Mode::Cbc, &key, Some(&zero), &cbc0).unwrap(), pt);
        let nonzero = [0x01u8; BLOCK];
        let cbc1 = encrypt(Mode::Cbc, &key, Some(&nonzero), &pt).unwrap();
        assert_ne!(&cbc1[..BLOCK], &ct[..], "非零 IV 下 CBC 首块应不同于 ECB 首块");
        assert_eq!(decrypt(Mode::Cbc, &key, Some(&nonzero), &cbc1).unwrap(), pt);
    }

    /// OpenSSL enc -sm4-* 生成的基准(空串/1 字节/整块/整块多 1/中文/3 整块):
    /// 加密结果逐字节相等,解密取回原文
    #[test]
    fn openssl_vectors_both_directions() {
        for v in vectors()["openssl"].as_array().unwrap() {
            let name = v["name"].as_str().unwrap();
            let mode = mode_of(v["mode"].as_str().unwrap());
            let key = hex16(v["key"].as_str().unwrap());
            let iv_s = v["iv"].as_str().unwrap();
            let iv_buf = if iv_s.is_empty() { None } else { Some(hex16(iv_s)) };
            let iv = iv_buf.as_ref();
            let pt = hex_bytes(v["plaintext"].as_str().unwrap());
            let ct = hex_bytes(v["ciphertext"].as_str().unwrap());
            assert_eq!(encrypt(mode, &key, iv, &pt).unwrap(), ct, "{name}/{:?} 加密与 OpenSSL 不一致", mode.name());
            assert_eq!(decrypt(mode, &key, iv, &ct).unwrap(), pt, "{name}/{:?} 解密取不回原文", mode.name());
        }
    }

    /// 密钥/IV 长度、缺 IV、密文长度、填充损坏:都要报可读的错,不能 panic 或吐乱码
    #[test]
    fn errors_are_readable() {
        let key = [7u8; BLOCK];
        let iv = [9u8; BLOCK];
        assert!(parse_hex16("0102", "密钥").unwrap_err().contains("16 字节"));
        assert!(parse_hex16("zz", "IV").unwrap_err().contains("非法字符"));
        assert!(parse_hex16("abc", "IV").unwrap_err().contains("偶数"));
        assert!(decrypt(Mode::Cbc, &key, None, &[0u8; 32]).unwrap_err().contains("需要 16 字节 IV"));
        assert!(decrypt(Mode::Ctr, &key, None, &[0u8; 5]).unwrap_err().contains("IV"));
        for mode in [Mode::Ecb, Mode::Cbc] {
            let e = decrypt(mode, &key, None.or(Some(&iv)), &[]).unwrap_err();
            assert!(e.contains("非零整数倍"), "{e}");
            let e = decrypt(mode, &key, None.or(Some(&iv)), &[0u8; 15]).unwrap_err();
            assert!(e.contains("非零整数倍"), "{e}");
        }
        // 密钥不对:能解出 16 字节,但填充字节对不上
        let ct = encrypt(Mode::Ecb, &key, None, b"hello").unwrap();
        let e = decrypt(Mode::Ecb, &[8u8; BLOCK], None, &ct).unwrap_err();
        assert!(e.contains("去填充失败"), "{e}");
        // 构造一个填充值越界的密文块(解密后末字节 = 17)
        let mut bad = encrypt(Mode::Ecb, &key, None, b"x").unwrap();
        let block = decrypt_block_raw(&key, &bad[..BLOCK].try_into().unwrap());
        let mut forged = block;
        forged[BLOCK - 1] = 17;
        bad.copy_from_slice(&encrypt_block_raw(&key, &forged));
        assert!(decrypt(Mode::Ecb, &key, None, &bad).unwrap_err().contains("去填充失败"));
    }

    /// Hex 输入里混进多字节字符(切到解密时输入框还是中文明文、或手敲了中文):
    /// 必须报错,不能按字节下标切字符而 panic——那会让整个应用崩掉
    #[test]
    fn hex_input_with_non_ascii_is_an_error_not_panic() {
        for bad in ["数镜", "数镜 SM4 加解密测试", "ab数cd", "0x数", "é", "密文\n数"] {
            let err = decode_text(TextFmt::Hex, bad).unwrap_err();
            assert!(err.contains("Hex"), "{bad:?}: {err}");
        }
    }

    /// 直接调块原语,给上一个测试伪造密文用
    fn decrypt_block_raw(key: &[u8; BLOCK], block: &[u8; BLOCK]) -> [u8; BLOCK] {
        let cipher = Sm4::new(&Key::<Sm4>::from(*key));
        let mut b = *block;
        run_block(&cipher, &mut b, false);
        b
    }

    fn encrypt_block_raw(key: &[u8; BLOCK], block: &[u8; BLOCK]) -> [u8; BLOCK] {
        let cipher = Sm4::new(&Key::<Sm4>::from(*key));
        let mut b = *block;
        run_block(&cipher, &mut b, true);
        b
    }

    /// 文本格式:Hex 容忍空白/0x/大小写,Base64 四种变体都收,UTF-8 只认合法文本
    #[test]
    fn text_formats() {
        assert_eq!(decode_text(TextFmt::Utf8, "数镜").unwrap(), "数镜".as_bytes());
        assert_eq!(decode_text(TextFmt::Hex, "0x68 1E\nDF,34").unwrap(), vec![0x68, 0x1e, 0xdf, 0x34]);
        assert_eq!(decode_text(TextFmt::Hex, "AbCd").unwrap(), vec![0xab, 0xcd]);
        assert!(decode_text(TextFmt::Hex, "abc").is_err());
        assert!(decode_text(TextFmt::Hex, "gg").is_err());
        for b64 in ["aGVsbG8=", "aGVsbG8", "aGVs\nbG8=", "_w==", "_w"] {
            let _ = decode_text(TextFmt::Base64, b64).unwrap_or_else(|e| panic!("{b64:?}: {e}"));
        }
        assert_eq!(decode_text(TextFmt::Base64, "aGVsbG8=").unwrap(), b"hello");
        assert!(decode_text(TextFmt::Base64, "***").is_err());
        assert_eq!(encode_text(TextFmt::Hex, &[0x68, 0x1e]).unwrap(), "681e");
        assert_eq!(encode_text(TextFmt::Base64, b"hello").unwrap(), "aGVsbG8=");
        assert_eq!(encode_text(TextFmt::Utf8, "数镜".as_bytes()).unwrap(), "数镜");
        assert!(encode_text(TextFmt::Utf8, &[0xff, 0xfe]).unwrap_err().contains("UTF-8"));
        // 随机密钥:32 个十六进制字符,两次不同
        let (a, b) = (random_hex16(), random_hex16());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
        assert!(parse_hex16(&a, "密钥").is_ok());
    }
}
