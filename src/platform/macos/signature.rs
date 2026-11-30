//! Verifies a release signature with the Security framework: ECDSA over P-256 with SHA-256, the
//! DER signature `openssl dgst -sha256 -sign` writes. No crypto code of our own.

use std::ffi::c_void;

type CFTypeRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFDataCreate(allocator: CFTypeRef, bytes: *const u8, length: isize) -> CFTypeRef;
    fn CFDictionaryCreate(
        allocator: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    fn CFRelease(value: CFTypeRef);
}

#[link(name = "Security", kind = "framework")]
extern "C" {
    static kSecAttrKeyType: CFTypeRef;
    static kSecAttrKeyTypeECSECPrimeRandom: CFTypeRef;
    static kSecAttrKeyClass: CFTypeRef;
    static kSecAttrKeyClassPublic: CFTypeRef;
    static kSecKeyAlgorithmECDSASignatureMessageX962SHA256: CFTypeRef;
    fn SecKeyCreateWithData(
        data: CFTypeRef,
        attributes: CFTypeRef,
        error: *mut CFTypeRef,
    ) -> CFTypeRef;
    fn SecKeyVerifySignature(
        key: CFTypeRef,
        algorithm: CFTypeRef,
        signed: CFTypeRef,
        signature: CFTypeRef,
        error: *mut CFTypeRef,
    ) -> bool;
}

/// Releases a CF object when dropped; null is allowed.
struct Owned(CFTypeRef);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer came from a Create function and is released once.
            unsafe { CFRelease(self.0) };
        }
    }
}

fn data(bytes: &[u8]) -> Owned {
    // SAFETY: CFDataCreate copies `bytes`.
    Owned(unsafe { CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize) })
}

/// `public_key` is the uncompressed point (65 bytes, starting 0x04).
pub fn verify_p256(public_key: &[u8], message: &[u8], signature: &[u8]) -> Result<(), String> {
    // SAFETY: every object passed is a live CF object from this function; outputs are released
    // by `Owned`.
    unsafe {
        let keys = [kSecAttrKeyType, kSecAttrKeyClass];
        let values = [kSecAttrKeyTypeECSECPrimeRandom, kSecAttrKeyClassPublic];
        let attributes = Owned(CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            2,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        ));
        let key_data = data(public_key);
        let mut error: CFTypeRef = std::ptr::null();
        let key = Owned(SecKeyCreateWithData(key_data.0, attributes.0, &mut error));
        let _error = Owned(error);
        if key.0.is_null() {
            return Err("更新公钥无效".into());
        }
        let (message, signature) = (data(message), data(signature));
        let mut error: CFTypeRef = std::ptr::null();
        let ok = SecKeyVerifySignature(
            key.0,
            kSecKeyAlgorithmECDSASignatureMessageX962SHA256,
            message.0,
            signature.0,
            &mut error,
        );
        let _error = Owned(error);
        if ok {
            Ok(())
        } else {
            Err("更新包签名不符，未安装".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::verify_p256;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    /// Made with `openssl ecparam -name prime256v1 -genkey` and `openssl dgst -sha256 -sign`;
    /// a throwaway test key, not the release key.
    const KEY: &str = "043993faffc262ae707a6b96f44edaad5d740b731014379bb87169d4fa5323b92051411455fe78b820fd6ba321480480e25816adb460603b84ca9c94f223e5658e";
    const SIGNATURE: &str = "3045022100c292ec432578543e4d957a8f6a78042a434b008c8e58cf738b57954e4dad738b0220618ec1c076072b9c126f99079d067f2c7e398f69a217510abf0078802b8a21bb";

    #[test]
    fn accepts_an_openssl_signature_and_rejects_any_change() {
        let message = b"hostwatch update test";
        verify_p256(&hex(KEY), message, &hex(SIGNATURE)).unwrap();
        assert!(verify_p256(&hex(KEY), b"hostwatch update tesT", &hex(SIGNATURE)).is_err());
        let mut tampered = hex(SIGNATURE);
        tampered[10] ^= 1;
        assert!(verify_p256(&hex(KEY), message, &tampered).is_err());
        assert!(verify_p256(&[4, 1, 2], message, &hex(SIGNATURE)).is_err());
    }
}
