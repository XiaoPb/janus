//! Process-local update routing based on Windows package metadata, not the EXE signature.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Delivery {
    Direct,
    #[cfg(any(windows, test))]
    Store,
    #[cfg(any(windows, test))]
    Sideload,
    #[cfg(any(windows, test))]
    Unknown,
}

impl Delivery {
    pub(crate) const fn github_checks(self) -> bool {
        match self {
            Self::Direct => true,
            #[cfg(any(windows, test))]
            Self::Sideload => true,
            #[cfg(any(windows, test))]
            Self::Store | Self::Unknown => false,
        }
    }

    pub(crate) const fn use_user_data_root(self) -> bool {
        match self {
            Self::Direct => false,
            #[cfg(any(windows, test))]
            Self::Store | Self::Sideload | Self::Unknown => true,
        }
    }
}

pub(crate) fn current() -> Delivery {
    #[cfg(windows)]
    {
        static DELIVERY: std::sync::OnceLock<Delivery> = std::sync::OnceLock::new();
        *DELIVERY.get_or_init(windows::detect)
    }
    #[cfg(not(windows))]
    Delivery::Direct
}

#[cfg(windows)]
mod windows {
    use super::Delivery;
    use ::windows::{
        ApplicationModel::{Package, PackageSignatureKind},
        Win32::{
            Foundation::{
                APPMODEL_ERROR_NO_PACKAGE, ERROR_INSUFFICIENT_BUFFER, RPC_E_CHANGED_MODE,
                WIN32_ERROR,
            },
            Storage::Packaging::Appx::GetCurrentPackageFullName,
            System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize},
        },
    };

    // No package is the only Win32 result that can bypass the WinRT signature query.
    fn classify(
        package_status: WIN32_ERROR,
        signature: impl FnOnce() -> Option<PackageSignatureKind>,
    ) -> Delivery {
        match package_status {
            APPMODEL_ERROR_NO_PACKAGE => Delivery::Direct,
            ERROR_INSUFFICIENT_BUFFER => match signature() {
                Some(PackageSignatureKind::Store) => Delivery::Store,
                Some(
                    PackageSignatureKind::None
                    | PackageSignatureKind::Developer
                    | PackageSignatureKind::Enterprise,
                ) => Delivery::Sideload,
                _ => Delivery::Unknown,
            },
            _ => Delivery::Unknown,
        }
    }

    struct WinRtScope(bool);

    impl Drop for WinRtScope {
        fn drop(&mut self) {
            if self.0 {
                // Balances both S_OK and S_FALSE, on the exact initiating thread.
                unsafe { RoUninitialize() };
            }
        }
    }

    fn signature() -> Option<PackageSignatureKind> {
        let _runtime = match unsafe { RoInitialize(RO_INIT_SINGLETHREADED) } {
            Ok(()) => WinRtScope(true),
            // Already running in a different apartment, which this scope does not own.
            Err(error) if error.code() == RPC_E_CHANGED_MODE => WinRtScope(false),
            Err(_) => return None,
        };
        Package::Current().and_then(|p| p.SignatureKind()).ok()
    }

    pub(super) fn detect() -> Delivery {
        let mut len = 0;
        // A null buffer only queries the required length; no package name is needed.
        let status = unsafe { GetCurrentPackageFullName(&mut len, None) };
        classify(status, signature)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn no_package_and_probe_errors_do_not_attempt_winrt() {
            assert_eq!(
                classify(APPMODEL_ERROR_NO_PACKAGE, || panic!("not packaged")),
                Delivery::Direct
            );
            assert_eq!(
                classify(WIN32_ERROR(5), || panic!("package probe failed")),
                Delivery::Unknown
            );
        }

        #[test]
        fn only_authoritative_package_kinds_select_managed_or_sideload() {
            for (kind, expected) in [
                (Some(PackageSignatureKind::Store), Delivery::Store),
                (Some(PackageSignatureKind::None), Delivery::Sideload),
                (Some(PackageSignatureKind::Developer), Delivery::Sideload),
                (Some(PackageSignatureKind::Enterprise), Delivery::Sideload),
                (Some(PackageSignatureKind::System), Delivery::Unknown),
                (Some(PackageSignatureKind(99)), Delivery::Unknown),
                (None, Delivery::Unknown),
            ] {
                assert_eq!(classify(ERROR_INSUFFICIENT_BUFFER, || kind), expected);
            }
        }

        #[test]
        fn native_unpackaged_test_process_is_direct() {
            assert_eq!(super::super::current(), Delivery::Direct);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_direct_and_sideload_offer_github_and_only_direct_uses_portable_roots() {
        for (delivery, github, user_root) in [
            (Delivery::Direct, true, false),
            (Delivery::Sideload, true, true),
            (Delivery::Store, false, true),
            (Delivery::Unknown, false, true),
        ] {
            assert_eq!(delivery.github_checks(), github);
            assert_eq!(delivery.use_user_data_root(), user_root);
        }
    }
}
