#![deny(unsafe_op_in_unsafe_fn)]

pub fn allow_downloads() -> bool {
    imp::allow_downloads()
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_int;

    const IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES: c_int = 3;
    const IOPOL_SCOPE_PROCESS: c_int = 0;
    const IOPOL_MATERIALIZE_DATALESS_FILES_ON: c_int = 2;

    unsafe extern "C" {
        fn setiopolicy_np(iotype: c_int, scope: c_int, policy: c_int) -> c_int;
    }

    pub(super) fn allow_downloads() -> bool {
        let status = unsafe {
            setiopolicy_np(
                IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
                IOPOL_SCOPE_PROCESS,
                IOPOL_MATERIALIZE_DATALESS_FILES_ON,
            )
        };
        status == 0
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub(super) fn allow_downloads() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn turns_the_policy_on_where_it_exists() {
        assert_eq!(super::allow_downloads(), cfg!(target_os = "macos"));
        assert_eq!(super::allow_downloads(), cfg!(target_os = "macos"));
    }
}
