//! Fail closed until the native viewer UI has a local confirmation flow.
use std::sync::Arc;

use iroh::endpoint::Connection;
use rc_proto::proto::Msg;
use tokio::sync::mpsc;

pub(crate) struct UnlockConnection;

impl UnlockConnection {
    pub(crate) fn new(_conn: &Connection, _read_only: bool) -> (Arc<Self>, mpsc::UnboundedReceiver<Msg>) {
        let (_tx, rx) = mpsc::unbounded_channel();
        (Arc::new(Self), rx)
    }
    pub(crate) fn info(&self, _supported: bool) {}
    pub(crate) fn offer(&self, _offer: super::flow::Offer) {}
    pub(crate) fn locked(&self, _locked: bool) {}
    pub(crate) fn hint(&self, _locked: bool) {}
    pub(crate) fn result(&self, _nonce: Vec<u8>, _status: u8) {}
    pub(crate) fn stream_ended(&self) {}
}

pub(crate) fn set_active(_connection: Option<Arc<UnlockConnection>>) {}
