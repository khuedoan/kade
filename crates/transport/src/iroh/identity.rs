//! Load one private device identity for all Iroh routes.

use iroh::{EndpointId, SecretKey};
use std::io;
use std::io::ErrorKind;
use std::path::Path;

/// Return the public key for SSH authorization and host identity checks.
///
/// # Errors
/// Fails if the device identity cannot be opened or created.
pub fn device_id() -> Result<EndpointId, kade_paths::Error> {
    Ok(device_key()?.public())
}

pub(super) fn device_key() -> Result<SecretKey, kade_paths::Error> {
    let path = kade_paths::identity()?;
    load_or_create(&path).map_err(|error| {
        let context = if cfg!(target_os = "ios") {
            "Cannot access device key".to_owned()
        } else {
            path.display().to_string()
        };
        kade_paths::Error::Lookup(context, error)
    })
}

fn load_or_create(path: &Path) -> io::Result<SecretKey> {
    use std::io::Read as _;

    let read = || -> io::Result<Option<SecretKey>> {
        let Some(mut file) = kade_paths::open_private(path)? else {
            return Ok(None);
        };

        let mut bytes = [0; 32];
        file.read_exact(&mut bytes)?;
        if file.read(&mut [0])? != 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "Invalid device key length",
            ));
        }
        Ok(Some(SecretKey::from_bytes(&bytes)))
    };

    if let Some(key) = read()? {
        return Ok(key);
    }

    let key = SecretKey::generate();
    match kade_paths::install_private(path, &key.to_bytes()) {
        Ok(()) => Ok(key),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            read()?.ok_or_else(|| io::Error::new(ErrorKind::NotFound, "Device key disappeared"))
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Result;
    use std::sync::Barrier;
    use std::{fs, thread};

    #[test]
    fn reject_partial_or_oversized_keys_without_changing_them() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("device.key");
        let key = load_or_create(&path)?;
        let original = key.to_bytes();

        for len in [0, 1, 31, 33, 4096] {
            let bytes = vec![0x55; len];
            fs::write(&path, &bytes)?;
            assert!(load_or_create(&path).is_err(), "Key length {len}");
            assert_eq!(fs::read(&path)?, bytes);
        }

        fs::write(&path, original)?;
        assert_eq!(load_or_create(&path)?.public(), key.public());

        Ok(())
    }

    #[test]
    fn concurrent_first_use_keeps_one_identity() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("device.key");
        let barrier = Barrier::new(4);

        thread::scope(|group| -> Result<()> {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    group.spawn(|| {
                        barrier.wait();
                        load_or_create(&path).map(|k| k.public())
                    })
                })
                .collect();

            for worker in workers {
                assert_eq!(worker.join().unwrap()?, load_or_create(&path)?.public());
            }

            Ok(())
        })
    }
}
