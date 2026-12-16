//! 試験のための RSA の鍵。repo に鍵を置かないように、その場で作る。

/// `openssl genrsa` に `args` を渡す。
pub async fn pem(args: &[&str]) -> Vec<u8> {
    let made = tokio::process::Command::new("openssl")
        .arg("genrsa")
        .args(args)
        .output()
        .await
        .expect("openssl を起こせない");
    assert!(made.status.success(), "openssl genrsa が落ちた");
    made.stdout
}
