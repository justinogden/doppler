//! Asks macOS where the user is, only when they want to go there.

use crate::geo::Point;

type Hear = Box<dyn Fn(Result<Point, &'static str>)>;

pub use platform::Locator;

#[cfg(target_os = "macos")]
mod platform {
    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{AnyThread, DefinedClass, define_class, msg_send};
    use objc2_core_location::{CLAuthorizationStatus, CLLocation, CLLocationManager, CLLocationManagerDelegate};
    use objc2_foundation::{NSArray, NSError};

    use super::Hear;
    use crate::geo::Point;

    const DENIED: &str = "Turn on location for Doppler in System Settings \u{203a} Privacy & Security";
    const UNKNOWN: &str = "Your Mac couldn\u{2019}t find its location";

    define_class!(
        // SAFETY: NSObject has no subclassing requirements, and `Delegate` has no `Drop`.
        #[unsafe(super(NSObject))]
        #[ivars = Hear]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl CLLocationManagerDelegate for Delegate {
            #[unsafe(method(locationManager:didUpdateLocations:))]
            fn updated(&self, _manager: &CLLocationManager, locations: &NSArray<CLLocation>) {
                if let Some(location) = locations.lastObject() {
                    let at = unsafe { location.coordinate() };
                    (self.ivars())(Ok(Point::from_lat_lon(at.latitude, at.longitude)));
                }
            }

            #[unsafe(method(locationManager:didFailWithError:))]
            fn failed(&self, manager: &CLLocationManager, _error: &NSError) {
                let denied = unsafe { manager.authorizationStatus() } == CLAuthorizationStatus::Denied;
                (self.ivars())(Err(if denied { DENIED } else { UNKNOWN }));
            }

            #[unsafe(method(locationManagerDidChangeAuthorization:))]
            fn authorized(&self, manager: &CLLocationManager) {
                // It also reports once when the manager is made, before anything was asked.
                if unsafe { manager.authorizationStatus() } != CLAuthorizationStatus::NotDetermined {
                    self.ask(manager);
                }
            }
        }
    );

    impl Delegate {
        fn ask(&self, manager: &CLLocationManager) {
            match unsafe { manager.authorizationStatus() } {
                CLAuthorizationStatus::NotDetermined => unsafe { manager.requestWhenInUseAuthorization() },
                CLAuthorizationStatus::Denied | CLAuthorizationStatus::Restricted => (self.ivars())(Err(DENIED)),
                _ => unsafe { manager.requestLocation() },
            }
        }
    }

    pub struct Locator {
        manager: Retained<CLLocationManager>,
        delegate: Retained<Delegate>,
    }

    impl Locator {
        /// Call on the main thread, whose run loop delivers the answers to `hear`.
        pub fn new(hear: impl Fn(Result<Point, &'static str>) + 'static) -> Self {
            let delegate = Delegate::alloc().set_ivars(Box::new(hear));
            let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
            let manager = unsafe { CLLocationManager::new() };
            // The manager holds its delegate weakly, so `Locator` keeps both.
            unsafe { manager.setDelegate(Some(ProtocolObject::from_ref(&*delegate))) };
            Self { manager, delegate }
        }

        /// Asks once, after asking permission the first time.
        pub fn request(&self) {
            self.delegate.ask(&self.manager);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::Hear;
    use crate::geo::Point;

    pub struct Locator(Hear);

    impl Locator {
        pub fn new(hear: impl Fn(Result<Point, &'static str>) + 'static) -> Self {
            Self(Box::new(hear))
        }

        pub fn request(&self) {
            (self.0)(Err("Doppler can find your location only on a Mac"));
        }
    }
}
