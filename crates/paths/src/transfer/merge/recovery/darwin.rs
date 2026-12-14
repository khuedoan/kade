use std::fs::File;
use std::os::fd::AsRawFd as _;

#[repr(C)]
struct VolumeAttributes {
    length: u32,
    returned: libc::attribute_set_t,
    uuid: libc::uuid_t,
}

pub(super) fn volume_uuid(file: &File) -> Option<libc::uuid_t> {
    let mut request = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS,
        volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut reply = VolumeAttributes {
        length: 0,
        returned: libc::attribute_set_t {
            commonattr: 0,
            volattr: 0,
            dirattr: 0,
            fileattr: 0,
            forkattr: 0,
        },
        uuid: [0; 16],
    };
    let size = size_of::<VolumeAttributes>();
    #[expect(
        unsafe_code,
        reason = "Darwin exposes the volume UUID through fgetattrlist"
    )]
    // SAFETY: The descriptor stays open. The requested fields match the C buffer and its size.
    let result = unsafe {
        libc::fgetattrlist(
            file.as_raw_fd(),
            (&raw mut request).cast(),
            (&raw mut reply).cast(),
            size,
            0,
        )
    };
    (result == 0
        && reply.length as usize == size
        && reply.returned.volattr & libc::ATTR_VOL_UUID != 0
        && reply.uuid != [0; 16])
        .then_some(reply.uuid)
}
