//! RSA 加解密与签名(RFC 8017):密钥对生成、PEM/DER 解析、
//! OAEP / PKCS#1 v1.5 加解密、PKCS#1 v1.5 / PSS 签名验签。
//!
//! 实现=RustCrypto `rsa` 0.10;基准=OpenSSL 4.1 签出、Node.js crypto 交叉
//! (见 tests/data/rsa_vectors.json)。两条如实告知的安全事实:
//! ① PKCS#1 v1.5 仍有 Marvin 时序攻击面(rustcrypto/RSA#626),仅为兼容保留,
//!    默认值用 OAEP / PSS;② PKCS#1 v1.5 解密是隐式拒绝——非法密文不报错,
//!    返回一段确定性的伪明文,结果不对时不要以为"解出来了"。

use getrandom::SysRng;
use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey};
use rsa::pkcs8::{
    DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey, LineEnding,
};
use rsa::sha2::{Sha256, Sha384, Sha512};
use rsa::traits::PublicKeyParts;
/// 再导出:上层(UI)要持有解析后的密钥,但不必直接依赖 rsa crate
pub use rsa::{PrivateKey, PublicKey};
use sha1_rsa::Sha1;

use crate::sm4_tool::{decode_text, TextFmt};

/// 摘要。SHA-1 只为兼容遗留系统保留
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hash {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    pub const ALL: [Hash; 4] = [Hash::Sha1, Hash::Sha256, Hash::Sha384, Hash::Sha512];

    pub fn name(self) -> &'static str {
        match self {
            Hash::Sha1 => "SHA-1",
            Hash::Sha256 => "SHA-256",
            Hash::Sha384 => "SHA-384",
            Hash::Sha512 => "SHA-512",
        }
    }

    /// 摘要输出字节数
    pub fn output_size(self) -> usize {
        match self {
            Hash::Sha1 => 20,
            Hash::Sha256 => 32,
            Hash::Sha384 => 48,
            Hash::Sha512 => 64,
        }
    }
}

/// OAEP 里 MGF1 的摘要:跟随主摘要,或固定 SHA-1(Java 的 OAEP 默认如此,
/// 是互操作最常见的坑:摘要对上了但 MGF1 不同,解起来就是报错)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mgf1 {
    Same,
    Sha1,
}

impl Mgf1 {
    pub fn name(self, hash: Hash) -> &'static str {
        match self {
            Mgf1::Same => hash.name(),
            Mgf1::Sha1 => "SHA-1",
        }
    }
}

/// 加解密方案
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncScheme {
    /// 遗留,仅为兼容;有 Bleichenbacher/Marvin 时序攻击面
    Pkcs1,
    Oaep,
}

/// 签名方案
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigScheme {
    Pkcs1,
    Pss,
}

/// 可生成的密钥位数
pub const GEN_BITS: [usize; 4] = [1024, 2048, 3072, 4096];

/// 密钥概况
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyInfo {
    /// 模长位数
    pub bits: usize,
    /// 公钥指数(十进制)
    pub exponent: String,
    pub private: bool,
}

/// 装着私钥 PEM,故意不实现 Debug(免得被整段打进日志)
pub struct Generated {
    /// PKCS#8(-----BEGIN PRIVATE KEY-----)
    pub private_pem: String,
    /// SPKI(-----BEGIN PUBLIC KEY-----)
    pub public_pem: String,
    pub bits: usize,
}

/// 按摘要分发到具体类型:每个分支里 `D` 是对应的摘要类型别名
macro_rules! with_hash {
    ($hash:expr, |$D:ident| $body:expr) => {
        match $hash {
            Hash::Sha1 => {
                type $D = Sha1;
                $body
            }
            Hash::Sha256 => {
                type $D = Sha256;
                $body
            }
            Hash::Sha384 => {
                type $D = Sha384;
                $body
            }
            Hash::Sha512 => {
                type $D = Sha512;
                $body
            }
        }
    };
}

/// OAEP:主摘要 × MGF1 摘要(MGF1 只开放"跟随主摘要"与"固定 SHA-1"两种)
macro_rules! oaep {
    ($hash:expr, $mgf:expr, |$D:ident, $M:ident| $body:expr) => {
        match ($hash, $mgf) {
            (Hash::Sha1, Mgf1::Same) | (Hash::Sha1, Mgf1::Sha1) => {
                type $D = Sha1;
                type $M = Sha1;
                $body
            }
            (Hash::Sha256, Mgf1::Same) => {
                type $D = Sha256;
                type $M = Sha256;
                $body
            }
            (Hash::Sha256, Mgf1::Sha1) => {
                type $D = Sha256;
                type $M = Sha1;
                $body
            }
            (Hash::Sha384, Mgf1::Same) => {
                type $D = Sha384;
                type $M = Sha384;
                $body
            }
            (Hash::Sha384, Mgf1::Sha1) => {
                type $D = Sha384;
                type $M = Sha1;
                $body
            }
            (Hash::Sha512, Mgf1::Same) => {
                type $D = Sha512;
                type $M = Sha512;
                $body
            }
            (Hash::Sha512, Mgf1::Sha1) => {
                type $D = Sha512;
                type $M = Sha1;
                $body
            }
        }
    };
}

// ---------------------------------------------------------------- 密钥解析与导出

/// PEM → (标签, Base64 主体);没有 BEGIN 行则视为"不是 PEM"返回 None。
/// 所有切点都落在 ASCII 标记上,不会切进多字节字符
fn pem_parts(text: &str) -> Option<(String, &str)> {
    const BEGIN: &str = "-----BEGIN ";
    let b = text.find(BEGIN)?;
    let rest = &text[b + BEGIN.len()..];
    let label_end = rest.find("-----")?;
    let label = rest[..label_end].trim().to_string();
    let after = &rest[label_end + 5..];
    let body = match after.find("-----END") {
        Some(i) => &after[..i],
        None => after,
    };
    Some((label, body))
}

/// 密钥文本(PEM 或裸 Base64 DER)→ (PEM 标签, DER 字节)
fn key_der(text: &str, what: &str) -> Result<(String, Vec<u8>), String> {
    let t = text.trim();
    if t.is_empty() {
        return Err(i18n::tf!("{what} is empty", "{what}为空"));
    }
    match pem_parts(t) {
        Some((label, body)) => {
            let der = decode_text(TextFmt::Base64, body)
                .map_err(|_| i18n::tf!("The PEM body of {what} is not valid Base64", "{what}的 PEM 内容不是合法 Base64"))?;
            Ok((label, der))
        }
        None => {
            let der = decode_text(TextFmt::Base64, t)
                .map_err(|_| i18n::tf!("{what} is not PEM, nor valid Base64 DER", "{what}不是 PEM,也不是合法的 Base64 DER"))?;
            Ok((String::new(), der))
        }
    }
}

/// 标签点明"贴错了东西"时的提示(两条命令都在 OpenSSL 4.1 上验证过)
fn label_hint(label: &str) -> Option<&'static str> {
    if label.contains("ENCRYPTED") {
        Some(i18n::t!("This private key is passphrase-protected; remove the passphrase first (openssl pkcs8 -in key -topk8 -nocrypt)", "这是带口令保护的私钥,请先解除口令再贴入(openssl pkcs8 -in 私钥 -topk8 -nocrypt)"))
    } else if label.contains("CERTIFICATE") {
        Some(i18n::t!("This is a certificate: extract the public key with openssl x509 -in cert -pubkey -noout", "这是证书:用 openssl x509 -in 证书 -pubkey -noout 提取公钥"))
    } else {
        None
    }
}

/// 解析 RSA 私钥:PKCS#8(BEGIN PRIVATE KEY)或 PKCS#1(BEGIN RSA PRIVATE KEY),
/// PEM 或裸 Base64 DER 都收
pub fn parse_private(text: &str) -> Result<PrivateKey, String> {
    let (label, der) = key_der(text, i18n::t!("private key", "私钥"))?;
    if label.contains("PUBLIC") {
        return Err(i18n::tf!("This is a public key ({label}), not a private key: put it in the public-key box", "这是公钥({label}),不是私钥:请填到公钥框"));
    }
    if let Some(h) = label_hint(&label) {
        return Err(h.to_string());
    }
    PrivateKey::from_pkcs8_der(&der)
        .or_else(|_| PrivateKey::from_pkcs1_der(&der))
        .map_err(|_| {
            i18n::t!("Cannot parse the private key: only RSA is supported — PKCS#8 (BEGIN PRIVATE KEY) or PKCS#1 (BEGIN RSA PRIVATE KEY), also as Base64 DER; non-RSA keys such as EC/Ed25519 are not supported", "无法解析私钥:只支持 RSA——PKCS#8(BEGIN PRIVATE KEY)或 PKCS#1(BEGIN RSA PRIVATE KEY),也可以是它们的 Base64 DER;EC/Ed25519 等非 RSA 密钥不支持").to_string()
        })
}

/// 解析 RSA 公钥:SPKI(BEGIN PUBLIC KEY)或 PKCS#1(BEGIN RSA PUBLIC KEY),
/// PEM 或裸 Base64 DER 都收。贴进来的是私钥时明确拒绝(免得把私钥当公钥复制出去)
pub fn parse_public(text: &str) -> Result<PublicKey, String> {
    let (label, der) = key_der(text, i18n::t!("public key", "公钥"))?;
    if label.contains("PRIVATE") {
        return Err(i18n::t!("This is a private key: put it in the private-key box, or click \"Derive public key from private key\"", "这是私钥:请填到私钥框,或点「从私钥导出公钥」").to_string());
    }
    if let Some(h) = label_hint(&label) {
        return Err(h.to_string());
    }
    PublicKey::from_public_key_der(&der)
        .or_else(|_| PublicKey::from_pkcs1_der(&der))
        .map_err(|_| {
            i18n::t!("Cannot parse the public key: only RSA is supported — SPKI (BEGIN PUBLIC KEY) or PKCS#1 (BEGIN RSA PUBLIC KEY), also as Base64 DER; non-RSA public keys such as EC/Ed25519 are not supported", "无法解析公钥:只支持 RSA——SPKI(BEGIN PUBLIC KEY)或 PKCS#1(BEGIN RSA PUBLIC KEY),也可以是它们的 Base64 DER;EC/Ed25519 等非 RSA 公钥不支持").to_string()
        })
}

fn bits_of(key: &impl PublicKeyParts) -> usize {
    key.n().bit_width() as usize
}

fn key_name(key: &impl PublicKeyParts) -> String {
    format!("RSA-{}", bits_of(key))
}

/// 大端字节 → 十进制字符串(不依赖大整数的 Display 语义)
fn be_bytes_decimal(bytes: &[u8]) -> String {
    // 十进制位,低位在前
    let mut digits: Vec<u8> = vec![0];
    for &b in bytes {
        let mut carry = b as u32;
        for d in digits.iter_mut() {
            let v = *d as u32 * 256 + carry;
            *d = (v % 10) as u8;
            carry = v / 10;
        }
        while carry > 0 {
            digits.push((carry % 10) as u8);
            carry /= 10;
        }
    }
    digits.iter().rev().map(|d| (b'0' + d) as char).collect()
}

pub fn info_private(key: &PrivateKey) -> KeyInfo {
    KeyInfo {
        bits: bits_of(key),
        exponent: be_bytes_decimal(&key.e_bytes()),
        private: true,
    }
}

pub fn info_public(key: &PublicKey) -> KeyInfo {
    KeyInfo {
        bits: bits_of(key),
        exponent: be_bytes_decimal(&key.e_bytes()),
        private: false,
    }
}

/// 由私钥导出 SPKI 公钥(-----BEGIN PUBLIC KEY-----)
pub fn public_pem_from_private(key: &PrivateKey) -> Result<String, String> {
    key.to_public_key()
        .to_public_key_pem(LineEnding::LF)
        .map_err(|e| i18n::tf!("Failed to derive the public key: {e}", "导出公钥失败:{e}"))
}

/// 生成密钥对:PKCS#8 私钥 + SPKI 公钥,指数 65537。4096 位可能要几秒,
/// 调用方放后台跑
pub fn generate(bits: usize) -> Result<Generated, String> {
    if !GEN_BITS.contains(&bits) {
        return Err(i18n::tf!(
            "Key size must be one of {}, got {bits}", "密钥位数应为 {} 之一,实际 {bits}",
            GEN_BITS.iter().map(|b| b.to_string()).collect::<Vec<_>>().join("/")
        ));
    }
    let key = PrivateKey::new(&mut SysRng, bits).map_err(|e| i18n::tf!("Key generation failed: {e}", "生成密钥失败:{e}"))?;
    let private_pem = key
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|e| i18n::tf!("Failed to serialize the private key: {e}", "序列化私钥失败:{e}"))?
        .to_string();
    let public_pem = public_pem_from_private(&key)?;
    Ok(Generated {
        private_pem,
        public_pem,
        bits,
    })
}

// ---------------------------------------------------------------- 加解密

/// 该密钥 + 方案下的明文上限(字节);None = 密钥太小,连空明文都放不下
pub fn max_plaintext(key: &PublicKey, scheme: EncScheme, hash: Hash) -> Option<usize> {
    let k = key.size();
    match scheme {
        EncScheme::Pkcs1 => k.checked_sub(11),
        EncScheme::Oaep => k.checked_sub(2 * hash.output_size() + 2),
    }
}

fn scheme_name(scheme: EncScheme, hash: Hash) -> String {
    match scheme {
        EncScheme::Pkcs1 => "PKCS#1 v1.5".to_string(),
        EncScheme::Oaep => format!("OAEP-{}", hash.name()),
    }
}

fn check_plaintext_len(
    key: &PublicKey,
    scheme: EncScheme,
    hash: Hash,
    len: usize,
) -> Result<(), String> {
    let name = key_name(key);
    match max_plaintext(key, scheme, hash) {
        Some(max) if len <= max => Ok(()),
        Some(max) => Err(i18n::tf!(
            "Plaintext too long: {name} + {} allows at most {max} bytes, got {len} bytes", "明文过长:{name} + {} 最多 {max} 字节,实际 {len} 字节",
            scheme_name(scheme, hash)
        )),
        None => Err(i18n::tf!(
            "Key too small: {name} (modulus {} bytes) cannot fit {}, needs at least {} bytes", "密钥太小:{name}(模长 {} 字节)放不下 {},至少需要 {} 字节",
            key.size(),
            scheme_name(scheme, hash),
            2 * hash.output_size() + 2
        )),
    }
}

/// 公钥加密。输出长度恒等于模长字节数
pub fn encrypt(
    key: &PublicKey,
    scheme: EncScheme,
    hash: Hash,
    mgf: Mgf1,
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    check_plaintext_len(key, scheme, hash, plaintext.len())?;
    match scheme {
        EncScheme::Pkcs1 => key
            .pkcs1v15_encrypt(plaintext)
            .map_err(|e| i18n::tf!("Encryption failed: {e}", "加密失败:{e}")),
        EncScheme::Oaep => oaep!(hash, mgf, |D, M| {
            key.encrypt(
                &mut SysRng,
                rsa::Oaep::<D, M>::new_with_mgf_hash(),
                plaintext,
            )
        })
        .map_err(|e| i18n::tf!("Encryption failed: {e}", "加密失败:{e}")),
    }
}

/// 私钥解密。密文长度必须等于模长字节数。
///
/// PKCS#1 v1.5 是隐式拒绝:密文/密钥不对时不报错,返回一段确定性的伪明文
pub fn decrypt(
    key: &PrivateKey,
    scheme: EncScheme,
    hash: Hash,
    mgf: Mgf1,
    ciphertext: &[u8],
) -> Result<Vec<u8>, String> {
    let k = key.size();
    if ciphertext.len() != k {
        return Err(i18n::tf!(
            "Ciphertext length must be {k} bytes ({}), got {} bytes: check the encoding (Base64/Hex) and that the right key was used", "密文长度应为 {k} 字节({}),实际 {} 字节:检查编码(Base64/Hex)与密钥是否选对",
            key_name(key),
            ciphertext.len()
        ));
    }
    match scheme {
        EncScheme::Pkcs1 => key.pkcs1v15_decrypt(ciphertext),
        EncScheme::Oaep => oaep!(hash, mgf, |D, M| {
            key.decrypt(rsa::Oaep::<D, M>::new_with_mgf_hash(), ciphertext)
        }),
    }
    .map_err(|_| i18n::t!("Decryption failed: the ciphertext does not match the key/padding parameters (check the key, scheme, digest and MGF1)", "解密失败:密文与密钥/填充参数不匹配(核对密钥、方案、摘要与 MGF1)").to_string())
}

// ---------------------------------------------------------------- 签名验签

/// 私钥签名(先对消息做摘要)。PSS 的盐长取摘要长度(OpenSSL/Java 的默认)
pub fn sign(key: &PrivateKey, scheme: SigScheme, hash: Hash, msg: &[u8]) -> Result<Vec<u8>, String> {
    if scheme == SigScheme::Pss && key.size() < 2 * hash.output_size() + 2 {
        return Err(i18n::tf!(
            "Key too small: {} (modulus {} bytes) cannot fit PSS + {}, needs at least {} bytes", "密钥太小:{}(模长 {} 字节)放不下 PSS + {},至少需要 {} 字节",
            key_name(key),
            key.size(),
            hash.name(),
            2 * hash.output_size() + 2
        ));
    }
    let r = match scheme {
        SigScheme::Pkcs1 => with_hash!(hash, |D| key.pkcs1v15_sign::<D>(msg)),
        SigScheme::Pss => with_hash!(hash, |D| key.pss_sign::<D>(msg)),
    };
    r.map_err(|e| i18n::tf!("Signing failed: {e}", "签名失败:{e}"))
}

/// 公钥验签。签名长度必须等于模长字节数。
///
/// `Ok(true)` = 有效;`Ok(false)` = 签名无效;`Err` = 没法验(长度不对等输入问题)。
/// PSS 的盐长自动识别(不同实现用的盐长不一定等于摘要长度)
pub fn verify(
    key: &PublicKey,
    scheme: SigScheme,
    hash: Hash,
    msg: &[u8],
    sig: &[u8],
) -> Result<bool, String> {
    let k = key.size();
    if sig.len() != k {
        return Err(i18n::tf!(
            "Signature length must be {k} bytes ({}), got {} bytes: check that the encoding (Base64/Hex) was chosen correctly", "签名长度应为 {k} 字节({}),实际 {} 字节:检查编码(Base64/Hex)是否选对",
            key_name(key),
            sig.len()
        ));
    }
    match scheme {
        SigScheme::Pkcs1 => match with_hash!(hash, |D| key.pkcs1v15_verify::<D>(msg, sig)) {
            Ok(()) => Ok(true),
            Err(rsa::Error::Verification) => Ok(false),
            Err(e) => Err(i18n::tf!("Verification failed: {e}", "无法验证:{e}")),
        },
        SigScheme::Pss => Ok(with_hash!(hash, |D| {
            let vk = rsa::pss::VerifyingKey::<D>::new_with_auto_salt_len(key.clone());
            match rsa::pss::Signature::try_from(sig) {
                Ok(sig) => rsa::signature::Verifier::verify(&vk, msg, &sig).is_ok(),
                Err(_) => false,
            }
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use rsa::pkcs1::{EncodeRsaPrivateKey, EncodeRsaPublicKey};
    use serde_json::Value;

    fn v() -> Value {
        serde_json::from_str(include_str!("../tests/data/rsa_vectors.json")).unwrap()
    }

    fn unhex(s: &str) -> Vec<u8> {
        assert_eq!(s.len() % 2, 0);
        s.as_bytes()
            .chunks(2)
            .map(|p| {
                (p[0] as char).to_digit(16).unwrap() as u8 * 16
                    + (p[1] as char).to_digit(16).unwrap() as u8
            })
            .collect()
    }

    fn unb64(s: &str) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD.decode(s).unwrap()
    }

    /// 向量里可选的摘要字段("sha1"…;PKCS#1 v1.5 加密为 null)
    fn hash_field(x: &Value) -> Option<Hash> {
        x["hash"].as_str().map(|h| match h {
            "sha1" => Hash::Sha1,
            "sha256" => Hash::Sha256,
            "sha384" => Hash::Sha384,
            "sha512" => Hash::Sha512,
            other => panic!("未知摘要 {other}"),
        })
    }

    fn enc_scheme_of(x: &Value) -> EncScheme {
        match x["scheme"].as_str().unwrap() {
            "pkcs1" => EncScheme::Pkcs1,
            "oaep" => EncScheme::Oaep,
            other => panic!("未知方案 {other}"),
        }
    }

    fn sig_scheme_of(x: &Value) -> SigScheme {
        match x["scheme"].as_str().unwrap() {
            "pkcs1" => SigScheme::Pkcs1,
            "pss" => SigScheme::Pss,
            other => panic!("未知方案 {other}"),
        }
    }

    /// OpenSSL 命令行里的摘要名(向量口径)
    fn openssl_name(hash: Hash) -> &'static str {
        match hash {
            Hash::Sha1 => "sha1",
            Hash::Sha256 => "sha256",
            Hash::Sha384 => "sha384",
            Hash::Sha512 => "sha512",
        }
    }

    /// 加密向量的 MGF1:与主摘要同名 = "跟随"(主摘要是 SHA-1 时固定 SHA-1 也等价),
    /// 否则就是"sha256 + MGF1-SHA-1"这类 Java 式组合;PKCS#1 v1.5 不用 MGF1
    fn mgf_field(e: &Value) -> Mgf1 {
        match e["mgf1"].as_str() {
            None => Mgf1::Same,
            Some(mgf) if Some(mgf) == hash_field(e).map(openssl_name) => Mgf1::Same,
            Some("sha1") => Mgf1::Sha1,
            Some(other) => panic!("向量里出现未预期的 MGF1 {other}"),
        }
    }

    fn pem_body(pem: &str) -> String {
        pem.lines().filter(|l| !l.starts_with("-----")).collect()
    }

    /// 与向量生成器同一套确定性填充消息
    fn pat(n: usize) -> Vec<u8> {
        (0..n).map(|i| ((i * 7 + 3) % 256) as u8).collect()
    }

    fn kpriv(k: &Value) -> PrivateKey {
        parse_private(k["private_pkcs8_pem"].as_str().unwrap()).unwrap()
    }

    fn kpub(k: &Value) -> PublicKey {
        parse_public(k["public_spki_pem"].as_str().unwrap()).unwrap()
    }

    fn key(v: &Value, name: &str) -> Value {
        v["keys"][name].clone()
    }

    /// 独立的小路:JWK 的 e(Base64URL 大端)→ 十进制,用来核对指数显示
    fn jwk_e_decimal(k: &Value) -> String {
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(k["jwk_e"].as_str().unwrap())
            .unwrap();
        bytes.iter().fold(0u64, |a, &b| a << 8 | b as u64).to_string()
    }

    /// 三把密钥 × 各种写法都能解析;位数/指数对;导出的 PEM/DER 与 OpenSSL 逐字节一致
    #[test]
    fn keys_parse_and_formats_match_openssl() {
        for (name, k) in v()["keys"].as_object().unwrap() {
            let bits = k["bits"].as_u64().unwrap() as usize;
            let e = jwk_e_decimal(k);
            let pkcs8 = k["private_pkcs8_pem"].as_str().unwrap();
            // 私钥:PKCS#8 PEM / PKCS#1 PEM / 裸 Base64 DER / CRLF 换行 + 首尾空白
            let crlf = format!("\n{}\n", pkcs8.replace('\n', "\r\n"));
            let priv_forms = [
                pkcs8.to_string(),
                k["private_pkcs1_pem"].as_str().unwrap().to_string(),
                k["private_pkcs8_der_b64"].as_str().unwrap().to_string(),
                crlf,
            ];
            for form in &priv_forms {
                let key = parse_private(form).unwrap_or_else(|err| panic!("{name}: {err}"));
                assert_eq!(
                    info_private(&key),
                    KeyInfo { bits, exponent: e.clone(), private: true },
                    "{name}: 私钥概况"
                );
            }
            let spki = k["public_spki_pem"].as_str().unwrap();
            let pub_forms = [
                spki.to_string(),
                k["public_pkcs1_pem"].as_str().unwrap().to_string(),
                k["public_spki_der_b64"].as_str().unwrap().to_string(),
            ];
            for form in &pub_forms {
                let key = parse_public(form).unwrap_or_else(|err| panic!("{name}: {err}"));
                assert_eq!(
                    info_public(&key),
                    KeyInfo { bits, exponent: e.clone(), private: false },
                    "{name}: 公钥概况"
                );
            }
            // 导出 = OpenSSL 的产物
            let (key, pk) = (kpriv(k), kpub(k));
            assert_eq!(
                pem_body(&key.to_pkcs8_pem(LineEnding::LF).unwrap()),
                pem_body(pkcs8),
                "{name}: PKCS#8 私钥 PEM"
            );
            assert_eq!(
                pem_body(&key.to_pkcs1_pem(LineEnding::LF).unwrap()),
                pem_body(k["private_pkcs1_pem"].as_str().unwrap()),
                "{name}: PKCS#1 私钥 PEM"
            );
            assert_eq!(
                pem_body(&public_pem_from_private(&key).unwrap()),
                pem_body(spki),
                "{name}: 由私钥导出的公钥 PEM"
            );
            assert_eq!(
                pem_body(&pk.to_pkcs1_pem(LineEnding::LF).unwrap()),
                pem_body(k["public_pkcs1_pem"].as_str().unwrap()),
                "{name}: PKCS#1 公钥 PEM"
            );
            assert_eq!(
                key.to_pkcs8_der().unwrap().as_bytes(),
                unb64(k["private_pkcs8_der_b64"].as_str().unwrap()),
                "{name}: 私钥 DER"
            );
            assert_eq!(
                pk.to_public_key_der().unwrap().as_bytes(),
                unb64(k["public_spki_der_b64"].as_str().unwrap()),
                "{name}: 公钥 DER"
            );
            // 公钥与私钥是同一把:私钥签的,这个公钥验得过
            let sig = sign(&key, SigScheme::Pkcs1, Hash::Sha256, b"pair").unwrap();
            assert_eq!(verify(&pk, SigScheme::Pkcs1, Hash::Sha256, b"pair", &sig), Ok(true));
        }
    }

    /// 明文上限与 OpenSSL 实测一致(含"密钥太小放不下"的那一格)
    #[test]
    fn max_plaintext_matches_openssl() {
        for l in v()["limits"].as_array().unwrap() {
            let k = key(&v(), l["key"].as_str().unwrap());
            let (scheme, hash) = (enc_scheme_of(l), hash_field(l).unwrap_or(Hash::Sha256));
            let got = max_plaintext(&kpub(&k), scheme, hash);
            let max = l["max"].as_i64().unwrap();
            let want = if max < 0 { None } else { Some(max as usize) };
            assert_eq!(got, want, "{} {} {:?}", l["key"], l["scheme"], l["hash"]);
        }
    }

    /// OpenSSL 与 Node 签出的密文都能解;自己加密的自己能解;换错 MGF1 就解不开
    #[test]
    fn encrypt_vectors_decrypt_and_roundtrip() {
        for e in v()["encrypt"].as_array().unwrap() {
            let k = key(&v(), e["key"].as_str().unwrap());
            let (priv_key, pub_key) = (kpriv(&k), kpub(&k));
            // PKCS#1 v1.5 加密向量没有摘要字段:给个占位,不会被用到
            let (scheme, hash, mgf) = (enc_scheme_of(e), hash_field(e).unwrap_or(Hash::Sha256), mgf_field(e));
            let (msg, ct) = (
                unhex(e["msg_hex"].as_str().unwrap()),
                unhex(e["ct_hex"].as_str().unwrap()),
            );
            let tag = format!(
                "{} {} {:?} {:?}+{:?} ({})",
                e["key"], e["msg"], scheme, hash, mgf, e["src"]
            );
            // 外部密文能解回原文
            assert_eq!(
                decrypt(&priv_key, scheme, hash, mgf, &ct).unwrap_or_else(|err| panic!("{tag}: {err}")),
                msg,
                "{tag}: 外部密文应解回原文"
            );
            // 自己加密 → 自己解密(含上限长度的消息)
            let mine = encrypt(&pub_key, scheme, hash, mgf, &msg).unwrap_or_else(|err| panic!("{tag}: {err}"));
            assert_eq!(mine.len(), pub_key.size(), "{tag}: 密文长度应等于模长");
            assert_eq!(decrypt(&priv_key, scheme, hash, mgf, &mine).unwrap(), msg, "{tag}: 自加密自解密");
            // OAEP:MGF1 换错就解不开(互操作的坑)。主摘要是 SHA-1 时两种选项等价,不测
            if scheme == EncScheme::Oaep && hash != Hash::Sha1 {
                let wrong = if mgf == Mgf1::Same { Mgf1::Sha1 } else { Mgf1::Same };
                assert!(decrypt(&priv_key, scheme, hash, wrong, &ct).is_err(), "{tag}: MGF1 不对应报错");
            }
        }
    }

    /// 超过上限 1 字节就报错并点名上限;密钥太小的组合任何明文都放不下
    #[test]
    fn too_long_plaintext_is_rejected() {
        for l in v()["limits"].as_array().unwrap() {
            let k = key(&v(), l["key"].as_str().unwrap());
            let (scheme, hash) = (enc_scheme_of(l), hash_field(l).unwrap_or(Hash::Sha256));
            let max = l["max"].as_i64().unwrap();
            let pub_key = kpub(&k);
            if max < 0 {
                let err = encrypt(&pub_key, scheme, hash, Mgf1::Same, b"x").unwrap_err();
                assert!(err.contains("密钥太小"), "{err}");
            } else {
                let err = encrypt(&pub_key, scheme, hash, Mgf1::Same, &pat(max as usize + 1)).unwrap_err();
                assert!(err.contains("明文过长") && err.contains(&format!("最多 {max} 字节")), "{err}");
            }
        }
    }

    /// OpenSSL 与 Node 的签名都验得过(含非默认盐长的 PSS);PKCS#1 v1.5 签名逐字节复现;
    /// 篡改一个字节就无效;有盐的 PSS 两次签名不同
    #[test]
    fn sign_vectors_verify_and_reproduce() {
        for s in v()["sign"].as_array().unwrap() {
            let k = key(&v(), s["key"].as_str().unwrap());
            let (priv_key, pub_key) = (kpriv(&k), kpub(&k));
            let (scheme, hash) = (sig_scheme_of(s), hash_field(s).unwrap());
            let (msg, sig) = (
                unhex(s["msg_hex"].as_str().unwrap()),
                unhex(s["sig_hex"].as_str().unwrap()),
            );
            let tag = format!("{} {} {:?} {:?} salt={} ({})", s["key"], s["msg"], scheme, hash, s["salt"], s["src"]);
            assert_eq!(verify(&pub_key, scheme, hash, &msg, &sig), Ok(true), "{tag}: 外部签名应有效");
            let mut bad = sig.clone();
            bad[0] ^= 1;
            assert_eq!(verify(&pub_key, scheme, hash, &msg, &bad), Ok(false), "{tag}: 篡改后应无效");
            let mine = sign(&priv_key, scheme, hash, &msg).unwrap_or_else(|err| panic!("{tag}: {err}"));
            assert_eq!(mine.len(), pub_key.size(), "{tag}: 签名长度应等于模长");
            assert_eq!(verify(&pub_key, scheme, hash, &msg, &mine), Ok(true), "{tag}: 自签自验");
            match scheme {
                SigScheme::Pkcs1 => assert_eq!(mine, sig, "{tag}: PKCS#1 v1.5 签名应逐字节相同"),
                SigScheme::Pss => assert_ne!(
                    mine,
                    sign(&priv_key, scheme, hash, &msg).unwrap(),
                    "{tag}: 有盐的 PSS 签名应带随机性"
                ),
            }
        }
    }

    /// 篡改负例 + 如实记录 PKCS#1 v1.5 解密的隐式拒绝:被改过的密文不报错,
    /// 给出一段不是原文的伪明文
    #[test]
    fn tampered_inputs() {
        let (v, t) = (v(), v()["tampered"].clone());
        let k2048 = key(&v, "rsa2048");
        let (priv_key, pub_key) = (kpriv(&k2048), kpub(&k2048));
        let s = &v["sign"].as_array().unwrap()[t["of"]["sign_index"].as_u64().unwrap() as usize];
        let (msg, sig) = (unhex(s["msg_hex"].as_str().unwrap()), unhex(s["sig_hex"].as_str().unwrap()));
        // 签名被改 / 消息被改:都是"签名无效"
        assert_eq!(verify(&pub_key, SigScheme::Pkcs1, Hash::Sha256, &msg, &unhex(t["sig_hex"].as_str().unwrap())), Ok(false));
        assert_eq!(verify(&pub_key, SigScheme::Pkcs1, Hash::Sha256, &unhex(t["sig_msg_hex"].as_str().unwrap()), &sig), Ok(false));
        // OAEP 密文被改:报错
        assert!(decrypt(&priv_key, EncScheme::Oaep, Hash::Sha256, Mgf1::Same, &unhex(t["oaep_ct_hex"].as_str().unwrap())).is_err());
        // PKCS#1 v1.5 密文被改:不报错,但也不是原文
        let e = v["encrypt"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["key"] == "rsa2048" && e["scheme"] == "pkcs1" && e["msg"] == "hello")
            .unwrap();
        let (msg, mut ct) = (unhex(e["msg_hex"].as_str().unwrap()), unhex(e["ct_hex"].as_str().unwrap()));
        ct[10] ^= 0x80;
        let out = decrypt(&priv_key, EncScheme::Pkcs1, Hash::Sha256, Mgf1::Same, &ct).unwrap();
        assert_ne!(out, msg, "隐式拒绝:返回的是伪明文");
        // 同一条被改过的密文,每次解出的伪明文相同(确定性)
        assert_eq!(out, decrypt(&priv_key, EncScheme::Pkcs1, Hash::Sha256, Mgf1::Same, &ct).unwrap());
    }

    /// 贴错框、证书、EC 密钥、带口令的私钥、垃圾、长度不对:都是点明原因的可读错误
    #[test]
    fn wrong_inputs_are_readable_errors() {
        let v = v();
        let (nr, k) = (&v["non_rsa"], key(&v, "rsa2048"));
        let (priv_key, pub_key) = (kpriv(&k), kpub(&k));
        // 贴错框
        assert!(parse_public(k["private_pkcs8_pem"].as_str().unwrap()).unwrap_err().contains("这是私钥"));
        assert!(parse_private(k["public_spki_pem"].as_str().unwrap()).unwrap_err().contains("这是公钥"));
        // 证书 / EC 密钥 / 带口令的私钥
        assert!(parse_public(nr["certificate_pem"].as_str().unwrap()).unwrap_err().contains("这是证书"));
        assert!(parse_private(nr["certificate_pem"].as_str().unwrap()).unwrap_err().contains("这是证书"));
        assert!(parse_private(nr["ec_private_pkcs8_pem"].as_str().unwrap()).unwrap_err().contains("只支持 RSA"));
        assert!(parse_public(nr["ec_public_spki_pem"].as_str().unwrap()).unwrap_err().contains("只支持 RSA"));
        assert!(parse_private(nr["encrypted_private_pem"].as_str().unwrap()).unwrap_err().contains("口令"));
        // 垃圾与空
        assert!(parse_private("这不是密钥").unwrap_err().contains("不是 PEM"));
        assert!(parse_public("").unwrap_err().contains("为空"));
        // 密文长度不对:点名期望长度与实际长度;长度对但内容是零:解密失败
        let err = decrypt(&priv_key, EncScheme::Pkcs1, Hash::Sha256, Mgf1::Same, &[0u8; 10]).unwrap_err();
        assert!(err.contains("密文长度应为 256 字节") && err.contains("实际 10 字节"), "{err}");
        assert!(decrypt(&priv_key, EncScheme::Oaep, Hash::Sha256, Mgf1::Same, &[0u8; 256]).unwrap_err().contains("解密失败"));
        // 签名长度不对:没法验(Err),不是"无效"(Ok(false))
        let err = verify(&pub_key, SigScheme::Pkcs1, Hash::Sha256, b"x", &[0u8; 255]).unwrap_err();
        assert!(err.contains("签名长度应为 256 字节") && err.contains("实际 255 字节"), "{err}");
        let err = verify(&pub_key, SigScheme::Pss, Hash::Sha256, b"x", &[]).unwrap_err();
        assert!(err.contains("签名长度"), "{err}");
        // 密钥太小签不了 PSS + SHA-512(OpenSSL 同样拒绝,见向量 sign_too_small)
        assert!(v["sign_too_small"]["openssl_refuses"] == true);
        let k1024 = key(&v, "rsa1024");
        assert!(sign(&kpriv(&k1024), SigScheme::Pss, Hash::Sha512, b"x").unwrap_err().contains("密钥太小"));
    }

    /// 生成:位数对、能解析回、导出的公钥与私钥配套、加解密与签名闭环
    #[test]
    fn generate_roundtrip() {
        for bits in [1024, 2048] {
            let g = generate(bits).unwrap();
            assert_eq!(g.bits, bits);
            let priv_key = parse_private(&g.private_pem).unwrap();
            let pub_key = parse_public(&g.public_pem).unwrap();
            assert_eq!(info_private(&priv_key), KeyInfo { bits, exponent: "65537".into(), private: true });
            assert_eq!(info_public(&pub_key).bits, bits);
            assert_eq!(public_pem_from_private(&priv_key).unwrap(), g.public_pem, "生成的公钥应等于由私钥导出的");
            let ct = encrypt(&pub_key, EncScheme::Oaep, Hash::Sha256, Mgf1::Same, b"fresh key").unwrap();
            assert_eq!(decrypt(&priv_key, EncScheme::Oaep, Hash::Sha256, Mgf1::Same, &ct).unwrap(), b"fresh key");
            for scheme in [SigScheme::Pkcs1, SigScheme::Pss] {
                let sig = sign(&priv_key, scheme, Hash::Sha256, b"fresh key").unwrap();
                assert_eq!(verify(&pub_key, scheme, Hash::Sha256, b"fresh key", &sig), Ok(true));
            }
        }
        // 不给 Generated 派生 Debug:它装着私钥,不该因为日志/断言失败被整段打印
        let err = match generate(1234) {
            Err(e) => e,
            Ok(_) => panic!("1234 位不应被接受"),
        };
        assert!(err.contains("1024/2048/3072/4096") && err.contains("1234"), "{err}");
    }

    #[test]
    fn decimal_exponent() {
        assert_eq!(be_bytes_decimal(&[0x01, 0x00, 0x01]), "65537");
        assert_eq!(be_bytes_decimal(&[]), "0");
        assert_eq!(be_bytes_decimal(&[0xff]), "255");
        // 超出 u64 的值(2^72 - 1)也要算对:指数最长 33 位,这里只是把进位路径跑满
        assert_eq!(be_bytes_decimal(&[0xff; 8]), "18446744073709551615");
        assert_eq!(be_bytes_decimal(&[0xff; 9]), "4722366482869645213695");
    }
}
