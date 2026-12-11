//! Token colors in inline `<svg>` markup. usvg only reads literal colors, so each token goes
//! through it as a stand-in color. [`SvgColors::bind`] then swaps the stand-ins in the
//! imported layers for the tokens' colors and binds the layers to the tokens.

use crate::model::tokens::{closing_paren, var_name};
use crate::model::{Color, Node, Paint, TokenProp, TokenSet, TokenValue};

pub struct SvgColors<'a> {
    tokens: &'a TokenSet,
    /// The token mode the markup shows, by name.
    mode: Option<&'a str>,
    /// Where an author's colors can be: the lowercase markup, the text color, and the
    /// markup's whole numbers joined by commas, for `rgb()`. No stand-in may match one.
    authored: String,
    /// Each token's stand-in, with the token's id and color.
    stand_ins: Vec<(Color, String, Color)>,
    /// The text color around the `<svg>`, or the stand-in for the token it follows.
    text: String,
    pub warnings: Vec<String>,
}

impl<'a> SvgColors<'a> {
    pub fn new(
        tokens: &'a TokenSet,
        mode: Option<&'a str>,
        markup: &str,
        (color, token): (Color, Option<String>),
    ) -> SvgColors<'a> {
        let numbers: Vec<&str> = (markup.split(|c: char| !c.is_ascii_digit()))
            .filter(|n| !n.is_empty())
            .collect();
        let mut s = SvgColors {
            tokens,
            mode,
            authored: format!(
                "{} {} ,{},",
                markup.to_ascii_lowercase(),
                color.to_hex(),
                numbers.join(",")
            ),
            stand_ins: Vec::new(),
            text: String::new(),
            warnings: Vec::new(),
        };
        s.text = match token {
            Some(t) => s.stand_in(t, color),
            None => color.to_hex(),
        };
        s
    }

    /// The text color around the `<svg>`, for the markup's root `color`.
    pub fn text(&self) -> &str {
        &self.text
    }

    fn stand_in(&mut self, token: String, color: Color) -> String {
        if let Some((c, ..)) = self.stand_ins.iter().find(|(_, t, _)| *t == token) {
            return c.to_hex();
        }
        let mut n = 0x5b_3e_d7u32;
        loop {
            let c = Color::rgb((n >> 16) as u8, (n >> 8) as u8, n as u8);
            let hex = c.to_hex();
            let rgb = format!(",{},{},{},", c.r, c.g, c.b);
            let free = !self.authored.contains(&hex) && !self.authored.contains(&rgb);
            if free && self.stand_ins.iter().all(|(used, ..)| *used != c) {
                self.stand_ins.push((c, token, color));
                return hex;
            }
            n = (n + 0x01_0b_35) & 0xff_ff_ff;
        }
    }

    /// Replace every `var()` in a paint or `color` with a stand-in. usvg can't read
    /// `color="currentColor"`, so that becomes `inherit`, which means the same.
    pub fn resolve(&mut self, markup: &str) -> String {
        const CURRENT: &str = "currentColor";
        let mut out = String::with_capacity(markup.len());
        let mut rest = markup;
        while let Some(i) = [rest.find("var("), rest.find(CURRENT)]
            .into_iter()
            .flatten()
            .min()
        {
            out.push_str(&rest[..i]);
            let tail = &rest[i..];
            if let Some(after) = tail.strip_prefix(CURRENT) {
                let inherits = property(&out) == Some("color");
                out.push_str(if inherits { "inherit" } else { CURRENT });
                rest = after;
                continue;
            }
            let Some(end) = closing_paren(tail) else {
                rest = tail;
                break;
            };
            let call = &tail[..=end];
            match property(&out) {
                Some(p @ ("fill" | "stroke" | "color" | "stop-color")) => {
                    let p = p.to_string();
                    out.push_str(&self.color(&p, call));
                }
                _ => out.push_str(call),
            }
            rest = &tail[end + 1..];
        }
        out.push_str(rest);
        out
    }

    fn color(&mut self, property: &str, call: &str) -> String {
        let mut value = call;
        while let Some(name) = var_name(value) {
            if let Some(t) = self.tokens.by_css_name(name)
                && let Some(TokenValue::Color(c)) = self.tokens.resolve_in(&t.id, self.mode)
            {
                return self.stand_in(t.id.clone(), c);
            }
            let inner = &value["var(".len()..value.len() - 1];
            let Some((_, fallback)) = inner.split_once(',') else {
                self.warn(format!(
                    "<svg> {property}: {value} names no color token, so it shows the text color."
                ));
                return self.text.clone();
            };
            value = fallback.trim();
        }
        value.to_string()
    }

    fn warn(&mut self, w: String) {
        if !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }

    /// The token a color read by usvg stands for, and the token's color with that color's alpha.
    fn token(&self, c: Color) -> Option<(String, Color)> {
        let (_, token, color) =
            (self.stand_ins.iter()).find(|(i, ..)| (i.r, i.g, i.b) == (c.r, c.g, c.b))?;
        let mut color = *color;
        color.a = (color.a as f64 * c.a as f64 / 255.0).round() as u8;
        Some((token.clone(), color))
    }

    pub fn bind(&mut self, n: &mut Node) {
        let mut tokens = Vec::new();
        let mut gradient = false;
        for p in &mut n.style.fills {
            match p {
                Paint::Solid { color } => {
                    if let Some((token, c)) = self.token(*color) {
                        tokens.push((TokenProp::Fill, token, color.a));
                        *color = c;
                    }
                }
                Paint::Linear { stops, .. } | Paint::Radial { stops, .. } => {
                    for s in stops {
                        if let Some((_, c)) = self.token(s.color) {
                            gradient = true;
                            s.color = c;
                        }
                    }
                }
                Paint::Image { .. } => {}
            }
        }
        if let Some(stroke) = &mut n.style.stroke
            && let Some((token, c)) = self.token(*stroke)
        {
            tokens.push((TokenProp::Stroke, token, stroke.a));
            *stroke = c;
        }
        if gradient {
            self.warn(
                "<svg>: gradient stops can't follow a token, so they keep its current color."
                    .into(),
            );
        }
        let paints = n.style.fills.len() + usize::from(n.style.stroke.is_some());
        for (prop, id, alpha) in tokens {
            if alpha < 255 {
                // A bound color must equal its token's, so the paint's opacity has to move to
                // the layer, which only works when the layer has no other paint.
                if paints > 1 {
                    self.warn(format!(
                        "<svg>: a shape with both a fill and a stroke can't follow a token on \
                         one with its own {0}-opacity, so the {0} keeps its current color.",
                        prop.key()
                    ));
                    continue;
                }
                n.style.opacity *= (alpha as f64 / 2.55).round() / 100.0;
                if let Some(v) = self.tokens.resolve_in(&id, self.mode) {
                    prop.write(n, &v);
                }
            }
            n.tokens.insert(prop, id);
        }
    }
}

/// The attribute or CSS property whose value starts where `before` ends, in `fill="` or
/// `fill: `.
fn property(before: &str) -> Option<&str> {
    let s = before.trim_end().trim_end_matches(['"', '\'']).trim_end();
    let s = s.strip_suffix(['=', ':'])?.trim_end();
    let start = s
        .rfind(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .map_or(0, |i| i + 1);
    Some(&s[start..]).filter(|p| !p.is_empty())
}
