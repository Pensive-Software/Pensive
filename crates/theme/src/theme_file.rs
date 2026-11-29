//! A theme as written in TOML: the theme it extends, and the palette, roles and fonts it sets.

use std::collections::BTreeMap;

use gpui::{Hsla, Rgba, SharedString};
use refineable::Refineable;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};

use crate::{
    ThemeFontsRefinement,
    colors::{SyntaxColorsRefinement, ThemeColorsRefinement},
};

/// A theme file. Roles are named by their field names, and each one is a hex color, the name of a
/// palette entry, or the name of another role, which it then follows. A name can take an opacity,
/// and be laid over another name:
///
/// ```toml
/// extends = "pensive-dark"
///
/// [palette]
/// gray_10 = "#9a9a9a"
///
/// [colors]
/// border_focus = "gray_10"
/// selection = "accent_solid 40%"
/// warning_outline = "diff_modified 45% over border"
///
/// [syntax]
/// keyword = "#ffd2a8"
/// method_call = "keyword"
///
/// [fonts]
/// code = "Geist Mono"
/// ```
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ThemeFile {
    /// The theme this one changes. `pensive-dark` when it's left out.
    pub extends: Option<SharedString>,
    pub palette: BTreeMap<SharedString, Hsla>,
    pub colors: BTreeMap<SharedString, ColorValue>,
    pub syntax: BTreeMap<SharedString, ColorValue>,
    pub fonts: ThemeFontsRefinement,
}

#[derive(Clone, Debug)]
pub enum ColorValue {
    Hex(Hsla),
    /// A palette entry, or failing that another role, looked up once every theme on the chain has
    /// set its palette and roles. It's faded to `opacity`, then laid `over` another name.
    Name {
        name: SharedString,
        opacity: Option<f32>,
        over: Option<SharedString>,
    },
}

impl<'de> Deserialize<'de> for ColorValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value.starts_with('#') {
            let color = Rgba::try_from(value.as_str()).map_err(serde::de::Error::custom)?;
            return Ok(Self::Hex(color.into()));
        }
        let percent = |word: &str| {
            let percent: f32 = word.strip_suffix('%')?.parse().ok()?;
            (0. ..=100.).contains(&percent).then_some(percent / 100.)
        };
        let words: Vec<&str> = value.split_whitespace().collect();
        let (name, opacity, over) = match words[..] {
            [name] => (name, None, None),
            [name, opacity] => (name, percent(opacity), None),
            [name, opacity, "over", under] => (name, percent(opacity), Some(under.into())),
            _ => (value.as_str(), None, None),
        };
        if words.len() > 1 && opacity.is_none() {
            return Err(serde::de::Error::custom(format!(
                "`{value}` isn't a hex color, a name, `<name> <percent>%` or \
                 `<name> <percent>% over <name>`"
            )));
        }
        Ok(Self::Name {
            name: name.to_string().into(),
            opacity,
            over,
        })
    }
}

impl ThemeFile {
    /// Reads a theme file. Returns what's wrong with it too: keys that aren't roles or fonts, and
    /// values that don't parse, which are left out.
    pub fn from_toml(source: &str) -> Result<(Self, Vec<String>), toml::de::Error> {
        let mut table: toml::Table = source.parse()?;
        let mut problems = Vec::new();
        if let Some(toml::Value::Table(palette)) = table.get_mut("palette") {
            drop_invalid::<BTreeMap<String, Hsla>>(palette, "palette.", &mut problems);
        }
        if let Some(toml::Value::Table(colors)) = table.get_mut("colors") {
            drop_unknown::<ThemeColorsRefinement>(colors, "colors.", &mut problems);
            drop_invalid::<BTreeMap<String, ColorValue>>(colors, "colors.", &mut problems);
        }
        if let Some(toml::Value::Table(syntax)) = table.get_mut("syntax") {
            drop_unknown::<SyntaxColorsRefinement>(syntax, "syntax.", &mut problems);
            drop_invalid::<BTreeMap<String, ColorValue>>(syntax, "syntax.", &mut problems);
        }
        if let Some(toml::Value::Table(fonts)) = table.get_mut("fonts") {
            drop_invalid::<ThemeFontsRefinement>(fonts, "fonts.", &mut problems);
        }
        drop_invalid::<Self>(&mut table, "", &mut problems);
        let file = serde_ignored::deserialize(toml::Value::Table(table), |path| {
            problems.push(format!("`{path}` isn't a theme key"))
        })?;
        Ok((file, problems))
    }

    /// Sets everything `over` sets, on top of this file.
    pub(crate) fn layer(&mut self, over: &Self) {
        self.palette.extend(over.palette.clone());
        self.colors.extend(over.colors.clone());
        self.syntax.extend(over.syntax.clone());
        self.fonts.refine(&over.fonts);
    }

    /// The roles as hex colors, `syntax` nested, in the shape `ThemeColors` deserializes from. A
    /// role naming something that isn't there, or a loop of roles naming each other, is reported
    /// and left out.
    pub(crate) fn resolve(&self, problems: &mut Vec<String>) -> toml::Table {
        let mut colors = self.resolve_table("colors", &self.colors, problems);
        let syntax = self.resolve_table("syntax", &self.syntax, problems);
        colors.insert("syntax".into(), toml::Value::Table(syntax));
        colors
    }

    fn resolve_table(
        &self,
        table: &str,
        roles: &BTreeMap<SharedString, ColorValue>,
        problems: &mut Vec<String>,
    ) -> toml::Table {
        roles
            .iter()
            .filter_map(|(role, value)| {
                let color = match self.color(value, &mut vec![role.as_ref()]) {
                    Ok(color) => color,
                    Err(problem) => {
                        problems.push(format!("`{table}.{role}` {problem}"));
                        return None;
                    }
                };
                let hex = toml::Value::try_from(color).expect("a color serializes as hex");
                Some((role.to_string(), hex))
            })
            .collect()
    }

    /// The color `value` stands for. `following` is the roles it was reached through, to catch a
    /// loop.
    #[expect(
        clippy::disallowed_methods,
        reason = "a theme file's opacities and `over` are worked out here"
    )]
    fn color<'a>(
        &'a self,
        value: &'a ColorValue,
        following: &mut Vec<&'a str>,
    ) -> Result<Hsla, String> {
        let (name, opacity, over) = match value {
            ColorValue::Hex(color) => return Ok(*color),
            ColorValue::Name {
                name,
                opacity,
                over,
            } => (name, opacity, over),
        };
        let mut color = self.named(name, &mut following.clone())?;
        if let Some(opacity) = opacity {
            color = color.opacity(*opacity);
        }
        if let Some(under) = over {
            color = self.named(under, following)?.blend(color);
        }
        Ok(color)
    }

    /// The palette entry or role called `name`.
    fn named<'a>(&'a self, name: &'a str, following: &mut Vec<&'a str>) -> Result<Hsla, String> {
        if let Some(color) = self.palette.get(name) {
            return Ok(*color);
        }
        let Some(role) = self.colors.get(name).or_else(|| self.syntax.get(name)) else {
            return Err(format!(
                "names `{name}`, which isn't a palette entry or a role"
            ));
        };
        if following.contains(&name) {
            return Err("names roles that lead back to it".into());
        }
        following.push(name);
        self.color(role, following)
    }
}

/// Removes each key of `entries` that isn't a field of `T`. `prefix` is the path to `entries` in
/// the file, for reporting.
fn drop_unknown<T: DeserializeOwned>(
    entries: &mut toml::Table,
    prefix: &str,
    problems: &mut Vec<String>,
) {
    entries.retain(|key, _| {
        let probe = toml::Table::from_iter([(key.to_string(), "#000000".into())]);
        let mut unknown = false;
        let known =
            serde_ignored::deserialize::<_, _, T>(toml::Value::Table(probe), |_| unknown = true)
                .is_ok();
        if known && !unknown {
            return true;
        }
        problems.push(format!("`{prefix}{key}` isn't a theme key"));
        false
    });
}

/// Removes each entry of `entries` that doesn't parse as part of `T`. `prefix` is the path to
/// `entries` in the file, for reporting.
fn drop_invalid<T: DeserializeOwned>(
    entries: &mut toml::Table,
    prefix: &str,
    problems: &mut Vec<String>,
) {
    entries.retain(|key, value| {
        let entry = toml::Table::from_iter([(key.to_string(), value.clone())]);
        match toml::Value::Table(entry).try_into::<T>() {
            Ok(_) => true,
            Err(error) => {
                problems.push(settings::bad_value(
                    &format!("{prefix}{key}"),
                    error.message(),
                ));
                false
            }
        }
    });
}
