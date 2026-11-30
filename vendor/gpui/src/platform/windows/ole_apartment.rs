use std::{marker::PhantomData, rc::Rc};

use windows::{
    Win32::System::Ole::{OleInitialize, OleUninitialize},
    core::Result,
};

/// One successful OLE initialization on the current thread, including S_FALSE.
/// Rc ownership keeps apartment-dependent resources on this same thread.
pub(crate) struct OleApartment {
    _thread_bound: PhantomData<Rc<()>>,
}

impl OleApartment {
    pub(crate) fn new() -> Result<Self> {
        // Both S_OK and S_FALSE require a matching OleUninitialize. A failed
        // call returns before constructing the guard and must not be balanced.
        unsafe { OleInitialize(None)? };
        Ok(Self {
            _thread_bound: PhantomData,
        })
    }
}

impl Drop for OleApartment {
    fn drop(&mut self) {
        // PhantomData<Rc<()>> prevents Send/Sync, even for an unshared guard.
        unsafe { OleUninitialize() };
    }
}

/// A foreground task may own COM resources without retaining a window.
/// Keep its value before the guard, including when an unpolled task is dropped.
pub(crate) struct OleBound<T> {
    value: T,
    _ole_apartment: Rc<OleApartment>,
}

impl<T> OleBound<T> {
    pub(crate) fn new(value: T, ole_apartment: Rc<OleApartment>) -> Self {
        Self {
            value,
            _ole_apartment: ole_apartment,
        }
    }

    // Use the whole wrapper as the async capture, rather than a bare field.
    pub(crate) fn get_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, future, thread};
    use windows::Win32::{
        Foundation::{CO_E_NOTINITIALIZED, E_FAIL, RPC_E_CHANGED_MODE},
        System::Com::{
            APTTYPE, APTTYPE_MAINSTA, APTTYPE_MTA, APTTYPE_STA, APTTYPEQUALIFIER,
            COINIT_MULTITHREADED, CoGetApartmentType, CoInitializeEx, CoUninitialize,
        },
    };

    fn apartment_type() -> Result<APTTYPE> {
        let mut kind = APTTYPE::default();
        let mut qualifier = APTTYPEQUALIFIER::default();
        unsafe { CoGetApartmentType(&mut kind, &mut qualifier)? };
        Ok(kind)
    }

    fn assert_uninitialized() {
        assert_eq!(apartment_type().unwrap_err().code(), CO_E_NOTINITIALIZED);
    }

    fn assert_sta() {
        assert!(matches!(apartment_type().unwrap(), APTTYPE_STA | APTTYPE_MAINSTA));
    }

    fn on_fresh_thread(test: impl FnOnce() + Send + 'static) {
        thread::spawn(test).join().unwrap();
    }

    #[test]
    fn ole_apartment_balances_initial_and_nested_success() {
        on_fresh_thread(|| {
            assert_uninitialized();
            let first = OleApartment::new().unwrap();
            assert_sta();
            let nested = OleApartment::new().unwrap();
            drop(first);
            assert_sta();
            drop(nested);
            assert_uninitialized();
        });
    }

    #[test]
    fn ole_apartment_releases_on_later_constructor_error() {
        on_fresh_thread(|| {
            fn fail_after_initialization() -> Result<()> {
                let _ole_apartment = OleApartment::new()?;
                Err(E_FAIL.into())
            }

            assert_uninitialized();
            assert_eq!(fail_after_initialization().unwrap_err().code(), E_FAIL);
            assert_uninitialized();
        });
    }

    #[test]
    fn ole_apartment_failed_initialization_preserves_existing_mta() {
        on_fresh_thread(|| {
            struct ExistingMta;
            impl Drop for ExistingMta {
                fn drop(&mut self) {
                    unsafe { CoUninitialize() };
                }
            }

            assert_uninitialized();
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
            let existing_mta = ExistingMta;
            let error = OleApartment::new().err().expect("MTA must reject OLE STA");
            assert_eq!(error.code(), RPC_E_CHANGED_MODE);
            assert_eq!(apartment_type().unwrap(), APTTYPE_MTA);
            drop(existing_mta);
            assert_uninitialized();
        });
    }

    // These dependency probes model application resource destruction, while
    // apartment observations above and below use actual Windows COM calls.
    // They do not create DirectX devices, a Shell helper, or a drag/drop target.
    struct ReleaseProbe(Rc<Cell<usize>>);

    impl Drop for ReleaseProbe {
        fn drop(&mut self) {
            assert_sta();
            self.0.set(self.0.get() + 1);
        }
    }

    #[test]
    fn ole_apartment_shared_owners_release_values_before_final_guard() {
        on_fresh_thread(|| {
            let apartment = Rc::new(OleApartment::new().unwrap());
            let releases = Rc::new(Cell::new(0));
            let first = OleBound::new(ReleaseProbe(releases.clone()), apartment.clone());
            let second = OleBound::new(ReleaseProbe(releases.clone()), apartment.clone());
            drop(apartment);
            drop(first);
            assert_eq!(releases.get(), 1);
            assert_sta();
            drop(second);
            assert_eq!(releases.get(), 2);
            assert_uninitialized();
        });
    }

    #[test]
    fn ole_apartment_unpolled_future_releases_value_before_guard() {
        on_fresh_thread(|| {
            let apartment = Rc::new(OleApartment::new().unwrap());
            let releases = Rc::new(Cell::new(0));
            let mut bound = OleBound::new(ReleaseProbe(releases.clone()), apartment.clone());
            let pending = async move {
                let _ = bound.get_mut();
                future::pending::<()>().await;
            };
            drop(apartment);
            assert_sta();
            assert_eq!(releases.get(), 0);
            drop(pending);
            assert_eq!(releases.get(), 1);
            assert_uninitialized();
        });
    }
}
