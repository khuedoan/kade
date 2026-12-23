use kade_client::connection::hosts::{self, SavedHost};
#[cfg(test)]
pub(crate) fn test_host(index: u8, label: &str) -> SavedHost {
    const IDS: [&str; 4] = [
        "14361b133182ce7aa97ddf22370a7fe436446e30323f3ec0c7a2ea4cd95c58da",
        "2946aede2f9a8e5fe8ef9c30773cf7a779d5e59b8c7ab845e19ac2d843cc3c7c",
        "046cd15dbb627b17f52739049f1c42f02f43535b7280435c7fce916529f408db",
        "6237689e31bea0485b2381613e17154dca0bb9160a8e168fee2b8e87a3daccbb",
    ];
    SavedHost::try_new(IDS[usize::from(index)].to_owned(), label.to_owned()).unwrap()
}
