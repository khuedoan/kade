use super::{MAX_FILE_NAME, MAX_RECEIPT, TransferError, valid_copy_component};

/// Final upload status when the publisher could not complete a checked change.
pub const UPLOAD_FAILURE_REPLY: u8 = 2;
const MAX_ENTRY: usize = MAX_FILE_NAME + 1 + MAX_RECEIPT;
/// Maximum payload of a publication failure, excluding its status byte.
pub const MAX_PUBLICATION_REPLY: usize = MAX_ENTRY + MAX_RECEIPT + 6;

/// An upload failed after the publisher began to apply the checked changes.
#[derive(Debug)]
pub struct UploadFailure {
    published: u32,
    entry: String,
    reason: String,
}

impl UploadFailure {
    /// Return the number of successful destination renames in the batch before the failure.
    #[must_use]
    pub const fn published(&self) -> u32 {
        self.published
    }

    /// Return the destination name and the failed entry below it.
    #[must_use]
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// Return the cause reported by the publisher.
    #[must_use]
    pub fn reason(&self) -> &str {
        &self.reason
    }

    /// Encode the status and the bounded publication failure.
    ///
    /// # Errors
    /// Rejects invalid relative entries and invalid reasons.
    pub fn encode(published: u32, entry: &str, reason: &str) -> Result<Vec<u8>, TransferError> {
        validate(entry, reason)?;
        let length = u16::try_from(entry.len()).map_err(|_| TransferError::PublicationReply)?;
        let mut bytes = Vec::with_capacity(7 + entry.len() + reason.len());
        bytes.push(UPLOAD_FAILURE_REPLY);
        bytes.extend_from_slice(&published.to_be_bytes());
        bytes.extend_from_slice(&length.to_be_bytes());
        bytes.extend_from_slice(entry.as_bytes());
        bytes.extend_from_slice(reason.as_bytes());
        Ok(bytes)
    }

    /// Decode the payload of a publication failure, after its status byte.
    ///
    /// # Errors
    /// Rejects malformed or oversized replies.
    pub fn decode(bytes: &[u8]) -> Result<Self, TransferError> {
        let [a, b, c, d, hi, lo, body @ ..] = bytes else {
            return Err(TransferError::PublicationReply);
        };
        let (entry, reason) = body
            .split_at_checked(usize::from(u16::from_be_bytes([*hi, *lo])))
            .ok_or(TransferError::PublicationReply)?;
        let entry = str::from_utf8(entry).map_err(|_| TransferError::PublicationReply)?;
        let reason = str::from_utf8(reason).map_err(|_| TransferError::PublicationReply)?;
        validate(entry, reason)?;
        Ok(Self {
            published: u32::from_be_bytes([*a, *b, *c, *d]),
            entry: entry.to_owned(),
            reason: reason.to_owned(),
        })
    }
}

fn validate(entry: &str, reason: &str) -> Result<(), TransferError> {
    if entry.len() > MAX_ENTRY
        || !entry.split('/').all(valid_copy_component)
        || reason.is_empty()
        || reason.len() > MAX_RECEIPT
        || reason.chars().any(char::is_control)
    {
        return Err(TransferError::PublicationReply);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{TransferError, UPLOAD_FAILURE_REPLY, UploadFailure};

    #[test]
    fn publication_failure_checks_the_wire_path_and_length() -> Result<(), TransferError> {
        let bytes = UploadFailure::encode(2, "site/sub/file", "Permission denied")?;
        assert_eq!(bytes[0], UPLOAD_FAILURE_REPLY);
        let failure = UploadFailure::decode(&bytes[1..])?;
        assert_eq!(failure.published(), 2);
        assert_eq!(failure.entry(), "site/sub/file");
        assert_eq!(failure.reason(), "Permission denied");

        let entry = "site/sub\\dir/Icon\r";
        let bytes = UploadFailure::encode(1, entry, "Permission denied")?;
        assert_eq!(UploadFailure::decode(&bytes[1..])?.entry(), entry);
        for (path, reason) in [
            ("site/\0file", "Failure"),
            ("site/../outside", "Failure"),
            (entry, "Failure\n"),
        ] {
            assert!(matches!(
                UploadFailure::encode(1, path, reason),
                Err(TransferError::PublicationReply)
            ));
        }

        for bytes in [&bytes[1..5], &bytes[1..9], b"\0\0\0\x01\0\x02/xerror"] {
            assert!(matches!(
                UploadFailure::decode(bytes),
                Err(TransferError::PublicationReply)
            ));
        }
        Ok(())
    }
}
