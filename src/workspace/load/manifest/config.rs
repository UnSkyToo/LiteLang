/// Project intent, before a profile has been selected. None means omitted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildOptions {
    pub platform: Option<String>,
    pub gc: Option<String>,
    pub dev: Option<String>,
    pub release: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildConfig {
    pub platform: String,
    pub profile: String,
    pub optimize: String,
    pub no_gc: bool,
}

const WINDOWS: &str = "windows-x64";
const PLATFORM_ERROR: &str = "平台只支持 windows-x64";
const OPTIMIZE_ERROR: &str = "优化目标需要 fast-build、speed 或 size";

fn optimization(value: &str) -> bool {
    matches!(value, "fast-build" | "speed" | "size")
}

impl BuildOptions {
    // Check every assignment, including profiles that this build won't use.
    pub(super) fn insert(
        &mut self,
        section: &str,
        key: &str,
        value: &str,
    ) -> Result<(), &'static str> {
        let slot = match (section, key) {
            ("[build]", "platform") if value != WINDOWS => return Err(PLATFORM_ERROR),
            ("[build]", "platform") => &mut self.platform,
            ("[build]", "gc") if !matches!(value, "auto" | "forbid") => {
                return Err("gc 需要 auto 或 forbid");
            }
            ("[build]", "gc") => &mut self.gc,
            ("[profile.dev]" | "[profile.release]", "optimize") if !optimization(value) => {
                return Err(OPTIMIZE_ERROR);
            }
            ("[profile.dev]", "optimize") => &mut self.dev,
            ("[profile.release]", "optimize") => &mut self.release,
            _ => return Err("未知的构建配置字段"),
        };
        if slot.is_some() {
            return Err("构建配置字段重复");
        }
        *slot = Some(value.to_owned());
        Ok(())
    }

    /// CLI overrides apply only to this request. Declaring a named profile
    /// does not select it. Legacy keeps the old module and machine settings.
    pub fn resolve(
        &self,
        platform: Option<&str>,
        profile: Option<&str>,
        optimize: Option<&str>,
        no_gc: bool,
    ) -> Result<BuildConfig, String> {
        let platform = platform.or(self.platform.as_deref()).unwrap_or(WINDOWS);
        if platform != WINDOWS {
            return Err(PLATFORM_ERROR.into());
        }
        let default = match profile {
            None => "legacy",
            Some("dev") => self.dev.as_deref().unwrap_or("fast-build"),
            Some("release") => self.release.as_deref().unwrap_or("speed"),
            _ => return Err("--profile 需要 dev 或 release".into()),
        };
        if optimize.is_some_and(|value| !optimization(value)) {
            return Err(OPTIMIZE_ERROR.into());
        }
        Ok(BuildConfig {
            platform: platform.to_owned(),
            profile: profile.unwrap_or("legacy").to_owned(),
            optimize: optimize.unwrap_or(default).to_owned(),
            no_gc: no_gc || self.gc.as_deref() == Some("forbid"),
        })
    }
}
