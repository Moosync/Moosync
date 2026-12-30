pub use types::player::PlayerError;

use crate::rodio::{DecoderError, widevine::WidevineError};

impl From<DecoderError> for PlayerError {
    #[tracing::instrument(level = "debug", skip_all)]
    fn from(e: DecoderError) -> Self {
        match e {
            DecoderError::Widevine(WidevineError::ConsentRequired) => {
                PlayerError::WidevineConsentRequired
            }
            other => PlayerError::DecoderError(format!("{other:?}")),
        }
    }
}
