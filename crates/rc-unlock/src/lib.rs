use std::time::Duration;

use anyhow::{Result, ensure};
use hpke::{
    Deserializable, Kem as KemTrait, OpModeR, OpModeS, Serializable,
    aead::{AeadTag, AesGcm128},
    inout::InOutBuf,
    kdf::HkdfSha256,
    kem::X25519HkdfSha256,
};
use zeroize::Zeroizing;

pub const SESSION_BINDING_LABEL: &[u8] = b"rc-unlock-v1";
pub const MAX_PASSWORD_BYTES: usize = 1024;
// 远端邀请窗口：手机端输入密码加本机验证通常远超 10 秒，过短只会得到“已过期”。
pub const OFFER_TTL: Duration = Duration::from_secs(300);

type Kem = X25519HkdfSha256;

pub fn transcript(nonce: &[u8], recipient: &[u8], account: &[u8], binding: &[u8]) -> Vec<u8> {
    let mut out = b"rc-unlock-v1\0transcript\0".to_vec();
    for field in [nonce, recipient, account, binding] {
        out.extend_from_slice(&(field.len() as u64).to_be_bytes());
        out.extend_from_slice(field);
    }
    out
}

pub fn validate_password(password: &[u8]) -> Result<()> {
    ensure!(
        password.len() <= MAX_PASSWORD_BYTES,
        "password exceeds byte limit"
    );
    ensure!(!password.contains(&0), "password contains NUL");
    Ok(())
}

pub struct ReceiverKey(<Kem as KemTrait>::PrivateKey);

impl ReceiverKey {
    pub fn generate() -> Self {
        Self(Kem::gen_keypair().0)
    }

    pub fn recipient(&self) -> Vec<u8> {
        Kem::sk_to_pk(&self.0).to_bytes().to_vec()
    }

    // 消费私钥，即使解封失败也不能再次使用这份挑战。
    pub fn open(
        self,
        transcript: &[u8],
        enc: &[u8],
        ciphertext: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>> {
        ensure!(
            (16..=MAX_PASSWORD_BYTES + 16).contains(&ciphertext.len()),
            "invalid ciphertext length"
        );
        let enc = <Kem as KemTrait>::EncappedKey::from_bytes(enc)?;
        let mut receiver = hpke::setup_receiver::<AesGcm128, HkdfSha256, Kem>(
            &OpModeR::Base,
            &self.0,
            &enc,
            transcript,
        )?;
        // 直接在可清零缓冲区解密，认证失败时也会擦除可能写入的明文。
        let (ciphertext, tag) = ciphertext.split_at(ciphertext.len() - 16);
        let tag = AeadTag::<AesGcm128>::from_bytes(tag)?;
        let mut plaintext = Zeroizing::new(ciphertext.to_vec());
        receiver.open_inout_detached(InOutBuf::from(plaintext.as_mut_slice()), transcript, &tag)?;
        validate_password(&plaintext)?;
        Ok(plaintext)
    }
}

pub fn seal(recipient: &[u8], transcript: &[u8], password: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    validate_password(password)?;
    let recipient = <Kem as KemTrait>::PublicKey::from_bytes(recipient)?;
    let (enc, ciphertext) = hpke::single_shot_seal::<AesGcm128, HkdfSha256, Kem>(
        &OpModeS::Base,
        &recipient,
        transcript,
        password,
        transcript,
    )?;
    Ok((enc.to_bytes().to_vec(), ciphertext))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(key: &ReceiverKey) -> Vec<u8> {
        transcript(&[1; 32], &key.recipient(), b"account-sid", &[2; 32])
    }

    #[test]
    fn password_round_trip() {
        for password in [
            Vec::new(),
            "密碼🔑".as_bytes().to_vec(),
            vec![b'x'; MAX_PASSWORD_BYTES],
        ] {
            let key = ReceiverKey::generate();
            let recipient = key.recipient();
            let transcript = offer(&key);
            let (enc, ciphertext) = seal(&recipient, &transcript, &password).unwrap();
            assert_eq!(enc.len(), 32);
            assert_eq!(
                &*key.open(&transcript, &enc, &ciphertext).unwrap(),
                &password
            );
        }
    }

    #[test]
    fn different_binding_is_rejected() {
        let key = ReceiverKey::generate();
        let recipient = key.recipient();
        let original = offer(&key);
        let (enc, ciphertext) = seal(&recipient, &original, b"password").unwrap();
        let changed = transcript(&[1; 32], &recipient, b"account-sid", &[3; 32]);
        assert!(key.open(&changed, &enc, &ciphertext).is_err());
    }

    #[test]
    fn different_receiver_key_is_rejected() {
        let key = ReceiverKey::generate();
        let transcript = offer(&key);
        let (enc, ciphertext) = seal(&key.recipient(), &transcript, b"password").unwrap();
        assert!(
            ReceiverKey::generate()
                .open(&transcript, &enc, &ciphertext)
                .is_err()
        );
    }

    #[test]
    fn tampered_transcript_is_rejected() {
        for index in 0..4 {
            let key = ReceiverKey::generate();
            let recipient = key.recipient();
            let original = offer(&key);
            let mut fields = [
                vec![1; 32],
                recipient.clone(),
                b"account-sid".to_vec(),
                vec![2; 32],
            ];
            fields[index][0] ^= 1;
            let changed = transcript(&fields[0], &fields[1], &fields[2], &fields[3]);
            let (enc, ciphertext) = seal(&recipient, &changed, b"password").unwrap();
            assert!(key.open(&original, &enc, &ciphertext).is_err());
        }
    }

    #[test]
    fn transcript_has_unambiguous_field_boundaries() {
        assert_ne!(
            transcript(b"ab", b"c", b"", b""),
            transcript(b"a", b"bc", b"", b"")
        );
        assert_eq!(
            transcript(b"", b"", b"", b""),
            [b"rc-unlock-v1\0transcript\0".as_slice(), &[0; 32],].concat()
        );
    }

    #[test]
    fn invalid_passwords_are_rejected_before_sealing_and_after_opening() {
        for password in [
            vec![b'x'; MAX_PASSWORD_BYTES + 1],
            b"a\0b".to_vec(),
            "密".repeat(342).into_bytes(),
        ] {
            let key = ReceiverKey::generate();
            let recipient = key.recipient();
            let transcript = offer(&key);
            assert!(validate_password(&password).is_err());
            assert!(seal(&recipient, &transcript, &password).is_err());
            let recipient = <Kem as KemTrait>::PublicKey::from_bytes(&recipient).unwrap();
            let (enc, ciphertext) = hpke::single_shot_seal::<AesGcm128, HkdfSha256, Kem>(
                &OpModeS::Base,
                &recipient,
                &transcript,
                &password,
                &transcript,
            )
            .unwrap();
            assert!(key.open(&transcript, &enc.to_bytes(), &ciphertext).is_err());
        }
    }

    #[test]
    fn malformed_envelope_is_rejected() {
        for length in [0, 15, 16, MAX_PASSWORD_BYTES + 17] {
            let key = ReceiverKey::generate();
            let transcript = offer(&key);
            assert!(key.open(&transcript, &[0; 32], &vec![0; length]).is_err());
        }
        let key = ReceiverKey::generate();
        let transcript = offer(&key);
        let (enc, mut ciphertext) = seal(&key.recipient(), &transcript, b"password").unwrap();
        ciphertext[0] ^= 1;
        assert!(key.open(&transcript, &enc, &ciphertext).is_err());
        assert!(seal(&[0; 31], b"", b"password").is_err());
    }
}
