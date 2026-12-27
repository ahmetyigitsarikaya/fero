use super::snapshot::decode_base64;

#[test]
fn base64_decoder_roundtrips_standard_vectors() {
    assert_eq!(decode_base64("").unwrap(), b"");
    assert_eq!(decode_base64("Zg==").unwrap(), b"f");
    assert_eq!(decode_base64("Zm8=").unwrap(), b"fo");
    assert_eq!(decode_base64("Zm9v").unwrap(), b"foo");
    assert_eq!(decode_base64("Zm9vYmFy").unwrap(), b"foobar");
    assert_eq!(decode_base64("Zm9v\nYmFy").unwrap(), b"foobar");
    assert!(decode_base64("abc").is_err());
    assert!(decode_base64("!!!!").is_err());
}
