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
    /// word -> (row, weight of the field it was found in)
    words: HashMap<String, Vec<(u32, f32)>>,
    /// Inverse length of each row, so that long texts do not win by size alone.
    brevity: Vec<f32>,
}

/// Words that people use for things that Blender calls differently.
const SYNONYMS: &[(&str, &[&str])] = &[
    ("align", &["orientation", "snap"]),
    ("attach", &["parent"]),
    ("cloth", &["cloth", "fabric"]),
    ("combine", &["join", "union", "merge"]),
    ("copy", &["duplicate"]),
    ("cut", &["bisect", "knife", "boolean"]),
    ("glass", &["transmission", "refraction"]),
    ("hole", &["boolean", "inset"]),
    ("merge", &["weld", "join", "remove_doubles"]),
    ("mesh", &["geometry"]),
    ("physics", &["rigidbody", "simulation"]),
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

impl Catalog {
    pub fn parse(answer: &str) -> Result<Catalog, String> {
        let Answer { rows } = serde_json::from_str(answer).map_err(|error| error.to_string())?;
        let mut words: HashMap<String, Vec<(u32, f32)>> = HashMap::new();
        let mut brevity = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            let mut best: HashMap<String, f32> = HashMap::new();
            let mut count = 0;
            for (text, weight) in [
                (&row.id, 4.0),
                (&row.name, 3.0),
                (&row.about, 1.0),
                (&row.words, 0.7),
            ] {
                for word in split(text) {
                    count += 1;
                    let entry = best.entry(word).or_default();
                    *entry = entry.max(weight);
                }
            }
            for (word, weight) in best {
                words.entry(word).or_default().push((index as u32, weight));
            }
            brevity.push(1.0 / (4.0 + count as f32).ln());
        }
        Ok(Catalog {
            rows,
            words,
            brevity,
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
        let mut scores: HashMap<u32, f32> = HashMap::new();
        let mut add = |word: &str, strength: f32| {
            let Some(found) = self.words.get(word) else {
                return false;
            };
            let rarity = (1.0 + self.rows.len() as f32 / found.len() as f32).ln();
            for &(row, weight) in found {
                *scores.entry(row).or_default() += weight * rarity * strength;
            }
            true
        };
        for word in split(query) {
            let known = add(&word, 1.0);
            if let Some((_, others)) = SYNONYMS.iter().find(|(name, _)| *name == word) {
                for other in *others {
                    add(other, 0.5);
                }
            }
            if !known && word.len() >= 4 {
                // An inflected or unfinished word: take what starts the same way.
                let stem: String = word.chars().take(word.chars().count().min(6)).collect();
                let similar: Vec<&String> = self
                    .words
                    .keys()
                    .filter(|other| other.starts_with(&stem))
                    .collect();
                for other in similar {
                    add(other, 0.6);
                }
            }
        }
        let mut found: Vec<(u32, f32)> = scores
            .into_iter()
            .filter(|(row, _)| kind.is_none_or(|kind| self.rows[*row as usize].kind == kind))
            .map(|(row, score)| {
                // What can be used as it is comes before the data type behind it.
                let usable = if self.rows[row as usize].kind == "type" {
                    0.8
                } else {
                    1.0
                };
                (row, score * usable * self.brevity[row as usize])
            })
            .collect();
        found.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        found
            .iter()
            .take(limit)
            .map(|(row, _)| &self.rows[*row as usize])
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
