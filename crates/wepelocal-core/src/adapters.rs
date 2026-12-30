use crate::{
    errors::Result,
    model::{RuntimeVersion, SiteId},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteStatus {
    Unknown,
    Stopped,
    Starting,
    Running,
    Stopping,
    Error,
}

pub trait ProcessStatus {
    fn status(&self, site: SiteId) -> Result<SiteStatus>;
}

pub trait RuntimeInventory {
    fn php_available(&self, version: &RuntimeVersion) -> Result<bool>;
}

pub trait DatabaseStatus {
    fn ready(&self) -> Result<bool>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    struct Fixture;
    impl ProcessStatus for Fixture {
        fn status(&self, _: SiteId) -> Result<SiteStatus> {
            Ok(SiteStatus::Running)
        }
    }
    impl RuntimeInventory for Fixture {
        fn php_available(&self, _: &RuntimeVersion) -> Result<bool> {
            Ok(false)
        }
    }
    impl DatabaseStatus for Fixture {
        fn ready(&self) -> Result<bool> {
            Ok(false)
        }
    }
    #[test]
    fn adapters_can_report_independent_states() {
        let fixture = Fixture;
        assert_eq!(
            fixture.status(SiteId(Uuid::new_v4())).unwrap(),
            SiteStatus::Running
        );
        assert!(
            !fixture
                .php_available(&RuntimeVersion::try_from("8.4.29".to_owned()).unwrap())
                .unwrap()
        );
        assert!(!fixture.ready().unwrap());
    }
}
