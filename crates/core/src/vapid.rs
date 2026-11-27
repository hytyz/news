use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VapidError {
    BadKey,
    BadEndpoint,
}

pub const TTL_SECS: i64 = 12 * 3600;

pub const PUSH_TTL_SECS: i64 = 86_400;

pub fn alert_still_deliverable(sent_at: i64, now: i64) -> bool {
    now - sent_at <= PUSH_TTL_SECS
}

pub fn audience(endpoint: &str) -> Result<String, VapidError> {
    let url = Url::parse(endpoint).map_err(|_| VapidError::BadEndpoint)?;
    if url.scheme() != "https" {
        return Err(VapidError::BadEndpoint);
    }
    let origin = url.origin();
    origin.is_tuple().then(|| origin.ascii_serialization()).ok_or(VapidError::BadEndpoint)
}

fn signing_key(private_b64: &str) -> Result<SigningKey, VapidError> {
    let bytes = URL_SAFE_NO_PAD.decode(private_b64.trim().trim_end_matches('=')).map_err(|_| VapidError::BadKey)?;
    SigningKey::from_slice(&bytes).map_err(|_| VapidError::BadKey)
}

pub fn public_key(private_b64: &str) -> Result<String, VapidError> {
    let key = signing_key(private_b64)?;
    let point = key.verifying_key().to_sec1_point(false);
    Ok(URL_SAFE_NO_PAD.encode(point.as_bytes()))
}

pub fn jwt(audience: &str, subject: &str, expires_at: i64, private_b64: &str) -> Result<String, VapidError> {
    let key = signing_key(private_b64)?;
    let header = URL_SAFE_NO_PAD.encode(r#"{"typ":"JWT","alg":"ES256"}"#);
    let claims = serde_json::json!({ "aud": audience, "exp": expires_at, "sub": subject }).to_string();
    let signing_input = format!("{header}.{}", URL_SAFE_NO_PAD.encode(claims));
    let signature: Signature = key.sign(signing_input.as_bytes());
    Ok(format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes())))
}

pub fn authorization(token: &str, public_b64: &str) -> String {
    format!("vapid t={token}, k={public_b64}")
}

pub fn gone(status: u16) -> bool {
    matches!(status, 404 | 410)
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::signature::Verifier;
    use p256::ecdsa::VerifyingKey;

    const PRIVATE: &str = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA";

    #[test]
    fn audience_table() {
        let cases = [
            ("https://fcm.googleapis.com/fcm/send/abc", Ok("https://fcm.googleapis.com".to_string())),
            ("https://push.example.com:8443/x", Ok("https://push.example.com:8443".to_string())),
            ("http://insecure.example.com/x", Err(VapidError::BadEndpoint)),
            ("nope", Err(VapidError::BadEndpoint)),
        ];
        for (endpoint, expected) in cases {
            assert_eq!(audience(endpoint), expected, "{endpoint}");
        }
    }

    #[test]
    fn deliverable_alert_table() {
        let now = 1_800_000_000;
        let cases = [
            (now, true),
            (now - 3_601, true),
            (now - PUSH_TTL_SECS, true),
            (now - PUSH_TTL_SECS - 1, false),
            (now + 10, true),
        ];
        for (sent_at, expected) in cases {
            assert_eq!(alert_still_deliverable(sent_at, now), expected, "{sent_at}");
        }
    }

    #[test]
    fn jwt_verifies_with_the_public_key() {
        let token = jwt("https://fcm.googleapis.com", "https://news.ytyz.ca", 1_800_000_000, PRIVATE).expect("valid key");
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(parts.len(), 3);
        let claims: serde_json::Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).expect("b64")).expect("json");
        assert_eq!(claims["aud"], "https://fcm.googleapis.com");
        assert_eq!(claims["exp"], 1_800_000_000);
        let public = URL_SAFE_NO_PAD.decode(public_key(PRIVATE).expect("key")).expect("b64");
        assert_eq!(public.len(), 65);
        let verifying = VerifyingKey::from_sec1_bytes(&public).expect("point");
        let signature = Signature::from_slice(&URL_SAFE_NO_PAD.decode(parts[2]).expect("b64")).expect("sig");
        assert!(verifying.verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature).is_ok());
    }

    #[test]
    fn bad_keys_are_rejected() {
        assert_eq!(jwt("https://a.example", "s", 1, "short"), Err(VapidError::BadKey));
        assert_eq!(public_key("!!!"), Err(VapidError::BadKey));
        assert_eq!(public_key(&URL_SAFE_NO_PAD.encode([0u8; 32])), Err(VapidError::BadKey));
    }

    #[test]
    fn header_and_gone() {
        assert_eq!(authorization("t.t.t", "PK"), "vapid t=t.t.t, k=PK");
        assert!(gone(404) && gone(410) && !gone(201) && !gone(429));
    }
}
