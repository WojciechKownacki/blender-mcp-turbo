//! Finds operators, data types, nodes and modifiers by what they are called or do.
//!
//! The running Blender sends its whole index once; every search after that happens here.

use serde::Deserialize;
use std::collections::HashMap;

/// One thing that Blender offers. The add-on sends each as a list of these five texts.
#[derive(Deserialize)]
pub struct Row {
    pub kind: String,
    pub id: String,
    pub name: String,
    pub about: String,
    words: String,
}

#[derive(Deserialize)]
struct Answer {
    rows: Vec<Row>,
}

pub struct Catalog {
    pub rows: Vec<Row>,
    words: HashMap<String, Vec<Posting>>,
    /// How many different words the name of each row has.
    name_lengths: Vec<f32>,
}

/// A word found in a row.
struct Posting {
    row: u32,
    /// Of the most important field that has the word.
    weight: f32,
    in_name: bool,
}

/// Words that people use for things that Blender calls differently.
const SYNONYMS: &[(&str, &[&str])] = &[
    ("align", &["orientation", "snap"]),
    ("attach", &["parent"]),
    ("combine", &["join", "union", "merge"]),
    ("copy", &["duplicate"]),
    ("corner", &["bevel"]),
    ("cut", &["bisect", "knife", "boolean"]),
    ("fabric", &["cloth"]),
    ("fog", &["volume"]),
    ("glass", &["transmission", "refraction"]),
    ("hole", &["boolean", "inset"]),
    ("merge", &["weld", "join"]),
    ("mesh", &["geometry"]),
    ("physics", &["rigidbody", "simulation"]),
    ("reduce", &["decimate"]),
    ("round", &["bevel", "smooth"]),
    ("scatter", &["distribute", "instance"]),
    ("skeleton", &["armature", "bone"]),
    ("smooth", &["shade", "subdivision"]),
    ("split", &["separate"]),
    ("thickness", &["solidify", "wireframe"]),
    ("unwrap", &["uv"]),
    ("video", &["sequencer", "strip"]),
];

/// Lower-case words; `PascalCase` and `snake_case` fall apart, a plural `s` falls off.
fn split(text: &str) -> impl Iterator<Item = String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut previous_lower = false;
    for letter in text.chars() {
        let starts_new = letter.is_uppercase() && previous_lower;
        if (!letter.is_alphanumeric() || starts_new) && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        if letter.is_alphanumeric() {
            word.extend(letter.to_lowercase());
        }
        previous_lower = letter.is_lowercase();
    }
    if !word.is_empty() {
        words.push(word);
    }
    words.into_iter().map(|word| match word.strip_suffix('s') {
        Some(stem) if stem.len() > 3 && !stem.ends_with('s') => stem.to_owned(),
        _ => word,
    })
}

/// Words that say nothing about what is wanted.
const FILLERS: &[&str] = &[
    "a", "an", "and", "as", "by", "do", "for", "from", "how", "i", "in", "into", "it", "of", "on",
    "or", "the", "to", "with",
];

/// What a kind of row is worth. Things that a step can use directly come before the data types
/// behind them, and the old nodes for brush textures last.
fn usefulness(row: &Row) -> f32 {
    match row.kind.as_str() {
        _ if row.id.starts_with("TextureNode") => 0.5,
        "modifier" | "constraint" => 1.2,
        "type" => 0.75,
        _ => 1.0,
    }
}

impl Catalog {
    pub fn parse(answer: &str) -> Result<Catalog, String> {
        let Answer { rows } = serde_json::from_str(answer).map_err(|error| error.to_string())?;
        let mut words: HashMap<String, Vec<Posting>> = HashMap::new();
        let mut name_lengths = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            let mut best: HashMap<String, (f32, bool)> = HashMap::new();
            for (text, weight) in [
                (&row.name, 4.0),
                (&row.id, 3.0),
                (&row.kind, 1.5),
                (&row.about, 1.0),
                (&row.words, 0.7),
            ] {
                for word in split(text) {
                    best.entry(word).or_insert((weight, weight == 4.0));
                }
            }
            let name_length = best.values().filter(|(_, in_name)| *in_name).count();
            name_lengths.push(name_length.max(1) as f32);
            for (word, (weight, in_name)) in best {
                words.entry(word).or_default().push(Posting {
                    row: index as u32,
                    weight,
                    in_name,
                });
            }
        }
        Ok(Catalog {
            rows,
            words,
            name_lengths,
        })
    }

    /// A row whose identifier is exactly this text.
    pub fn exact(&self, name: &str, kind: Option<&str>) -> Option<&Row> {
        let name = name
            .trim()
            .trim_start_matches("bpy.ops.")
            .trim_start_matches("bpy.types.");
        self.rows.iter().find(|row| {
            row.id.eq_ignore_ascii_case(name) && kind.is_none_or(|kind| row.kind == kind)
        })
    }

    /// The best rows for a query, best first.
    pub fn search(&self, query: &str, kind: Option<&str>, limit: usize) -> Vec<&Row> {
        #[derive(Default)]
        struct Match {
            score: f32,
            /// Share of the query that was found, and of the name that was asked for.
            wanted: f32,
            named: f32,
        }
        let asked: Vec<String> = split(query)
            .filter(|word| !FILLERS.contains(&word.as_str()))
            .collect();
        let mut matches: HashMap<u32, Match> = HashMap::new();
        for word in &asked {
            // Each row counts once per word of the query, with its best variant.
            let mut found: HashMap<u32, (f32, bool)> = HashMap::new();
            for (variant, strength) in self.variants(word) {
                let postings = self.words.get(variant).map_or(&[][..], Vec::as_slice);
                let rarity = (1.0 + self.rows.len() as f32 / (1 + postings.len()) as f32).ln();
                for posting in postings {
                    let score = posting.weight * rarity * strength;
                    let best = found.entry(posting.row).or_default();
                    *best = (best.0.max(score), best.1 || posting.in_name);
                }
            }
            for (row, (score, in_name)) in found {
                let entry = matches.entry(row).or_default();
                entry.score += score;
                entry.wanted += 1.0 / asked.len() as f32;
                entry.named += f32::from(u8::from(in_name));
            }
        }
        let mut ranked: Vec<(u32, f32)> = matches
            .into_iter()
            .map(|(row, found)| {
                let place = row as usize;
                let named = (found.named / self.name_lengths[place]).min(1.0);
                let fit = (0.3 + 0.7 * found.wanted) * (0.4 + 0.6 * named);
                (row, found.score * fit * usefulness(&self.rows[place]))
            })
            .filter(|(row, _)| kind.is_none_or(|kind| self.rows[*row as usize].kind == kind))
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        ranked
            .iter()
            .take(limit)
            .map(|(row, _)| &self.rows[*row as usize])
            .collect()
    }

    /// The word itself, words that Blender uses for the same thing, and, for a word that Blender
    /// does not use at all, words that begin like it.
    fn variants<'a>(&'a self, word: &'a str) -> Vec<(&'a str, f32)> {
        let mut variants = vec![(word, 1.0)];
        if let Some((_, others)) = SYNONYMS.iter().find(|(name, _)| *name == word) {
            variants.extend(others.iter().map(|other| (*other, 0.7)));
        }
        if !self.words.contains_key(word) && word.len() >= 4 {
            let stem: String = word
                .chars()
                .take(word.chars().count().clamp(4, 6))
                .collect();
            let similar = self.words.keys().filter(|other| other.starts_with(&stem));
            variants.extend(similar.map(|other| (other.as_str(), 0.6)));
        }
        variants
    }

    /// Property names of a data type that a query mentions.
    pub fn properties<'a>(row: &'a Row, query: &str) -> Vec<&'a str> {
        if row.kind != "type" {
            return Vec::new();
        }
        let asked: Vec<String> = split(query).collect();
        row.words
            .split(' ')
            .filter(|property| split(property).any(|word| asked.contains(&word)))
            .take(8)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        let rows = serde_json::json!({"rows": [
            ["operator", "mesh.bevel", "Bevel", "Cut into selected items at an angle", ""],
            ["operator", "uv.smart_project", "Smart UV Project", "Projection unwraps the selected faces", ""],
            ["node", "ShaderNodeTexNoise", "Noise Texture", "Generate fractal Perlin noise", "noise_dimensions"],
            ["type", "SubsurfModifier", "Subdivision Surface Modifier", "", "levels render_levels"],
            ["modifier", "SUBSURF", "Subdivision Surface", "Subdivide the mesh using Catmull-Clark", ""],
        ]});
        Catalog::parse(&rows.to_string()).unwrap()
    }

    #[test]
    fn names_fall_apart_into_words() {
        let words: Vec<String> = split("ShaderNodeTexNoise uv.smart_project Faces glass").collect();
        assert_eq!(
            words,
            [
                "shader", "node", "tex", "noise", "uv", "smart", "project", "face", "glass"
            ]
        );
    }

    #[test]
    fn finds_by_name_by_meaning_and_by_synonym() {
        let catalog = catalog();
        let first = |query| catalog.search(query, None, 3)[0].id.as_str();
        assert_eq!(first("noise texture"), "ShaderNodeTexNoise");
        assert_eq!(first("round the edges"), "mesh.bevel");
        assert_eq!(first("unwrapping"), "uv.smart_project");
        assert_eq!(first("subdivision"), "SUBSURF");
        assert_eq!(
            catalog.search("subdivision", Some("type"), 3)[0].id,
            "SubsurfModifier"
        );
        assert!(catalog.search("zzz", None, 3).is_empty());
    }

    #[test]
    fn exact_names_may_carry_their_module() {
        let catalog = catalog();
        assert_eq!(
            catalog.exact("bpy.ops.mesh.bevel", None).unwrap().id,
            "mesh.bevel"
        );
        assert_eq!(catalog.exact("subsurf", None).unwrap().kind, "modifier");
        assert!(catalog.exact("subsurf", Some("node")).is_none());
    }
}
