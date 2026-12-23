#[cfg(test)]
mod tests {
    use {
        crate::MaskoidField,
        std::collections::BTreeMap,
        super::*,
    };

    #[test]
    fn non_identifier_keys_are_quoted() {
        let mut fields = BTreeMap::new();
        fields.insert("avatar-url".to_string(), MaskoidField::new(Maskoid::option(Maskoid::string())));
        fields.insert("a b".to_string(), MaskoidField::new(Maskoid::int()));
        fields.insert("ok_1".to_string(), MaskoidField::new(Maskoid::int()));
        let mut variants = BTreeMap::new();
        variants.insert("my-tag".to_string(), MaskoidField::new(Maskoid::int()));
        let mut bindings = BTreeMap::new();
        bindings.insert("R".to_string(), Maskoid::record(fields));
        bindings.insert("U".to_string(), Maskoid::tagged_union(variants));
        let out = generate_typescript(&SchemaskV1 {
            bindings: bindings,
            default: None,
        });
        assert!(out.contains("\"avatar-url\"?: string | null"), "{}", out);
        assert!(out.contains("\"a b\": number"), "{}", out);
        assert!(out.contains("  ok_1: number"), "{}", out);
        assert!(out.contains("{ \"my-tag\": number }"), "{}", out);
    }
}

use {
    crate::{
        Maskoid,
        v1::SchemaskV1,
    },
    serde_json,
};

/// Generate typescript types that, if used to produce data, would serialize to
/// json that matches a schema.
pub fn generate_typescript(schema: &SchemaskV1) -> String {
    let mut sorted: Vec<_> = schema.bindings.iter().collect();
    sorted.sort_by_key(|(k, _)| k.as_str());
    return sorted.iter().map(|(name, maskoid)| {
        /// Escapes `*/` so it cannot prematurely close a block comment.
        fn escape_jsdoc(s: &str) -> String {
            return s.replace("*/", "* /");
        }

        /// Returns a TypeScript type expression for the given maskoid.
        fn ts_type(maskoid: &Maskoid) -> String {
            fn ts_key(key: &str) -> String {
                let mut chars = key.chars();
                let ident = match chars.next() {
                    Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$' => {
                        chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
                    },
                    _ => false,
                };
                if ident {
                    return key.to_string();
                }
                return serde_json::to_string(key).unwrap();
            }

            return match maskoid {
                Maskoid::Null(_) => "null".to_string(),
                Maskoid::String(_) => "string".to_string(),
                Maskoid::ConstString(cs) => {
                    serde_json::to_string(cs.value.as_str()).unwrap()
                },
                Maskoid::Bool(_) => "boolean".to_string(),
                Maskoid::Int(_) | Maskoid::Float(_) => "number".to_string(),
                Maskoid::Any(_) => "unknown".to_string(),
                Maskoid::Ref(r) => r.name.clone(),
                Maskoid::Option(el) => {
                    if matches!(el.element.as_ref(), Maskoid::Option(_)) {
                        // Nested option: inner encoded as {"element": `<value>`}
                        format!("{{ value: {} }} | null", ts_type(&el.element))
                    } else {
                        format!("{} | null", ts_type(&el.element))
                    }
                },
                Maskoid::Set(el) => format!("Array<{}>", ts_type(&el.element)),
                Maskoid::List(el) => format!("Array<{}>", ts_type(&el.element)),
                Maskoid::StringMap(el) => {
                    format!("Record<string, {}>", ts_type(&el.element))
                },
                Maskoid::Tuple(m) => {
                    let types: Vec<String> = m.elements.iter().map(|f| ts_type(&f.maskoid)).collect();
                    format!("[{}]", types.join(", "))
                },
                Maskoid::TaggedUnion(m) => {
                    let mut sorted: Vec<_> = m.variants.iter().collect();
                    sorted.sort_by_key(|(k, _)| k.as_str());
                    sorted.iter().map(|(vname, variant)| {
                        let maybe_doc = match variant.description.as_deref() {
                            None => String::new(),
                            Some(d) => format!("/** {} */ ", escape_jsdoc(d)),
                        };
                        if matches!(variant.maskoid, Maskoid::Null(_)) {
                            return format!("{}{}", maybe_doc, serde_json::to_string(vname.as_str()).unwrap());
                        }
                        format!("{}{{ {}: {} }}", maybe_doc, ts_key(vname), ts_type(&variant.maskoid))
                    }).collect::<Vec<_>>().join("\n  | ")
                },
                Maskoid::Record(r) => {
                    let mut sorted: Vec<_> = r.fields.iter().collect();
                    sorted.sort_by_key(|(k, _)| k.as_str());
                    let field_strs: Vec<String> = sorted.iter().map(|(fname, field)| {
                        let doc = match field.description.as_deref() {
                            None => String::new(),
                            Some(d) => format!("  /** {} */\n", escape_jsdoc(d)),
                        };
                        let key = ts_key(fname);
                        return match &field.maskoid {
                            Maskoid::Option(el) => {
                                if matches!(el.element.as_ref(), Maskoid::Option(_)) {
                                    format!("{}  {}?: {{ value: {} }} | null", doc, key, ts_type(&el.element))
                                } else {
                                    format!("{}  {}?: {} | null", doc, key, ts_type(&el.element))
                                }
                            },
                            other => format!("{}  {}: {}", doc, key, ts_type(other)),
                        };
                    }).collect();
                    format!("{{\n{};\n}}", field_strs.join(";\n"))
                },
            };
        }

        let doc = match maskoid.description() {
            None => String::new(),
            Some(d) => format!("/** {} */\n", escape_jsdoc(d)),
        };
        format!("{}type {} = {};\n", doc, name, ts_type(maskoid))
    }).collect::<Vec<_>>().join("\n");
}
