//! Language, notification and update preferences, stored in the app's user defaults, and the system's
//! languages.

use super::*;
use objc2_foundation::{NSLocale, NSUserDefaults};

const LANGUAGE_KEY: &str = "language";
const NOTIFICATIONS_KEY: &str = "notifications";
const AUTO_UPDATE_KEY: &str = "autoUpdate";
const READOUT_KEY: &str = "menubarReadout";
const LAST_UPDATE_CHECK_KEY: &str = "lastUpdateCheck";

pub(super) fn load_choice() -> LanguageChoice {
    autoreleasepool(|_| {
        NSUserDefaults::standardUserDefaults()
            .stringForKey(&NSString::from_str(LANGUAGE_KEY))
            .and_then(|value| LanguageChoice::from_key(&value.to_string()))
            .unwrap_or(LanguageChoice::System)
    })
}

pub(super) fn save_choice(choice: LanguageChoice) {
    autoreleasepool(|_| {
        let value = NSString::from_str(choice.key());
        // SAFETY: an NSString is a valid property-list value for user defaults.
        unsafe {
            NSUserDefaults::standardUserDefaults()
                .setObject_forKey(Some(&value), &NSString::from_str(LANGUAGE_KEY))
        };
    });
}

/// Notifications are on unless the person turned them off.
pub(super) fn load_notifications() -> bool {
    autoreleasepool(|_| {
        let defaults = NSUserDefaults::standardUserDefaults();
        let key = NSString::from_str(NOTIFICATIONS_KEY);
        defaults.objectForKey(&key).is_none() || defaults.boolForKey(&key)
    })
}

pub(super) fn save_notifications(on: bool) {
    autoreleasepool(|_| {
        NSUserDefaults::standardUserDefaults()
            .setBool_forKey(on, &NSString::from_str(NOTIFICATIONS_KEY))
    });
}

/// The menu-bar reading is off unless the person turned it on.
pub(super) fn load_readout() -> bool {
    autoreleasepool(|_| {
        NSUserDefaults::standardUserDefaults().boolForKey(&NSString::from_str(READOUT_KEY))
    })
}

pub(super) fn save_readout(on: bool) {
    autoreleasepool(|_| {
        NSUserDefaults::standardUserDefaults().setBool_forKey(on, &NSString::from_str(READOUT_KEY))
    });
}

/// Automatic update checks are on unless the person turned them off.
pub(super) fn load_auto_update() -> bool {
    autoreleasepool(|_| {
        let defaults = NSUserDefaults::standardUserDefaults();
        let key = NSString::from_str(AUTO_UPDATE_KEY);
        defaults.objectForKey(&key).is_none() || defaults.boolForKey(&key)
    })
}

pub(super) fn save_auto_update(on: bool) {
    autoreleasepool(|_| {
        NSUserDefaults::standardUserDefaults()
            .setBool_forKey(on, &NSString::from_str(AUTO_UPDATE_KEY))
    });
}

/// When updates were last checked (Unix seconds), so a relaunch does not check again.
pub(super) fn load_last_update_check() -> Option<u64> {
    autoreleasepool(|_| {
        let seconds = NSUserDefaults::standardUserDefaults()
            .integerForKey(&NSString::from_str(LAST_UPDATE_CHECK_KEY));
        (seconds > 0).then_some(seconds as u64)
    })
}

pub(super) fn save_last_update_check(at: u64) {
    autoreleasepool(|_| {
        NSUserDefaults::standardUserDefaults()
            .setInteger_forKey(at as isize, &NSString::from_str(LAST_UPDATE_CHECK_KEY))
    });
}

/// macOS's preferred languages, most preferred first (for example `zh-Hans-CN`).
pub(super) fn preferred_languages() -> Vec<String> {
    autoreleasepool(|_| {
        NSLocale::preferredLanguages()
            .iter()
            .map(|tag| tag.to_string())
            .collect()
    })
}

pub(super) fn current_ui(choice: LanguageChoice) -> Ui {
    Ui::new(choice, &preferred_languages())
}
