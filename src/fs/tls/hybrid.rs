//! Client key share for TLS 1.3 X25519MLKEM768 (group 0x11ec).
//! RustCrypto handles ML-KEM, rustls's ring provider handles X25519 including
//! peer validation, and rustls handles the transcript, HKDF and Finished.
//! This adapter only joins the two shares and secrets in wire order.
use ml_kem::{Decapsulate, Generate, KeyExport, ml_kem_768::DecapsulationKey};
use rustls::crypto::ring::kx_group::X25519;
use rustls::crypto::{ActiveKeyExchange, CompletedKeyExchange, SharedSecret, SupportedKxGroup};
use rustls::ffdhe_groups::FfdheGroup;
use rustls::{Error, NamedGroup, PeerMisbehaved, ProtocolVersion};
use zeroize::Zeroize;

#[derive(Debug)]
pub(super) struct Hybrid;

impl SupportedKxGroup for Hybrid {
    fn name(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }

    fn usable_for_version(&self, version: ProtocolVersion) -> bool {
        version == ProtocolVersion::TLSv1_3
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        None
    }

    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        let x25519 = X25519.start()?;
        let kem = DecapsulationKey::try_generate().map_err(|_| Error::FailedToGetRandomBytes)?;
        // 1184-byte encapsulation key followed by the 32-byte X25519 point.
        let public = [kem.encapsulation_key().to_bytes().as_slice(), x25519.pub_key()].concat();
        Ok(Box::new(Exchange { kem, x25519, public }))
    }

    fn start_and_complete(&self, _: &[u8]) -> Result<CompletedKeyExchange, Error> {
        Err(Error::General("X25519MLKEM768 is client-only".into()))
    }
}

struct Exchange {
    kem: DecapsulationKey,
    x25519: Box<dyn ActiveKeyExchange>,
    public: Vec<u8>,
}

impl ActiveKeyExchange for Exchange {
    fn group(&self) -> NamedGroup {
        Hybrid.name()
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        None
    }

    fn pub_key(&self) -> &[u8] {
        &self.public
    }

    fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        // The server sends a ciphertext, not an encapsulation key.
        let (ciphertext, point) = peer.split_at_checked(1088)
            .filter(|(_, point)| point.len() == 32)
            .ok_or(PeerMisbehaved::InvalidKeyShare)?;
        let classical = self.x25519.complete(point)?;
        let mut pq = self.kem.decapsulate_slice(ciphertext).map_err(|_| PeerMisbehaved::InvalidKeyShare)?;
        let shared = SharedSecret::from([pq.as_slice(), classical.secret_bytes()].concat());
        pq.as_mut_slice().zeroize();
        Ok(shared)
    }

    // rustls only offers or accepts this second key share when X25519
    // is also enabled in the provider. It saves a retry on classical servers.
    fn hybrid_component(&self) -> Option<(NamedGroup, &[u8])> {
        Some((self.x25519.group(), self.x25519.pub_key()))
    }

    fn complete_hybrid_component(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        self.x25519.complete(peer)
    }
}
