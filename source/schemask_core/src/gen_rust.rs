#[cfg(test)]
mod tests {
    use {
        crate::MaskoidField,
        std::collections::BTreeMap,
        super::*,
    };

    #[test]
    #[should_panic(expected = "collides")]
    fn helper_name_collision_is_an_error() {
        let rec = |k: &str| Maskoid::record({
            let mut f = BTreeMap::new();
            f.insert(k.to_string(), MaskoidField::new(Maskoid::record(BTreeMap::new())));
            f
        });
        let mut bindings = BTreeMap::new();
        bindings.insert("Foo".to_string(), rec("bar_baz"));
        bindings.insert("FooBar".to_string(), rec("baz"));
        bindings.insert("FooBarBaz2".to_string(), Maskoid::int());
        generate_rust(&SchemaskV1 {
            bindings: bindings,
            default: None,
        });
    }
}

use {
    crate::{
        Maskoid,
        MaskoidField,
        v1::SchemaskV1,
    },
    heck::{
        ToSnakeCase,
        ToUpperCamelCase,
    },
    proc_macro2::{
        Ident,
        Span,
        TokenStream,
    },
    quote::{
        format_ident,
        quote,
    },
    std::collections::BTreeMap,
};

/// Generate rust types that would serialize to json that matches a schema.
pub fn generate_rust(schema: &SchemaskV1) -> String {
    let code = generate_rust_tokens(schema).to_string();
    return genemichaels_lib::format_str(&code, &genemichaels_lib::FormatConfig::default())
        .map(|r| r.rendered)
        .unwrap_or(code);
}

pub fn generate_rust_tokens(schema: &SchemaskV1) -> TokenStream {
    fn to_ident(cased: &str) -> Ident {
        if cased.is_empty() {
            return Ident::new("_field", Span::call_site());
        }
        if syn::parse_str::<Ident>(cased).is_ok() {
            return Ident::new(cased, Span::call_site());
        }
        if syn::parse_str::<Ident>(&format!("r#{}", cased)).is_ok() {
            return Ident::new_raw(cased, Span::call_site());
        }
        return Ident::new(&format!("_{}", cased), Span::call_site());
    }

    fn rename_attr(key: &str, ident: &Ident) -> TokenStream {
        let name = ident.to_string();
        if name.strip_prefix("r#").unwrap_or(&name) == key {
            return quote!{
            };
        }
        return quote!{
            #[serde(rename = #key)]
        };
    }

    fn generate_docattr(desc: Option<&str>) -> TokenStream {
        return match desc {
            None => quote!{
            },
            Some(s) => quote!{
                #[doc = #s]
            },
        };
    }

    struct CodeGen {
        extra_defs: Vec<TokenStream>,
        used: std::collections::BTreeSet<String>,
    }

    impl CodeGen {
        fn fresh(&mut self, hint: &str) -> String {
            if !self.used.insert(hint.to_string()) {
                panic!(
                    "schemask: generated name `{}` collides with another binding or variant; give the colliding binding a distinct name",
                    hint
                );
            }
            return hint.to_string();
        }

        fn gen_record(
            &mut self,
            name: &str,
            fields: &BTreeMap<String, MaskoidField>,
            description: Option<&str>,
        ) -> TokenStream {
            let ident = format_ident!("{}", name);
            let doc = generate_docattr(description);
            let mut sorted_fields: Vec<_> = fields.iter().collect();
            sorted_fields.sort_by_key(|(k, _)| k.as_str());
            let field_tokens: Vec<TokenStream> = sorted_fields.iter().map(|(fname, field)| {
                let fident = to_ident(&fname.to_snake_case());
                let frename = rename_attr(fname, &fident);
                let mut pascal = String::new();
                let mut capitalize = true;
                for c in fname.chars() {
                    if c == '_' || c == '-' {
                        capitalize = true;
                    } else if capitalize {
                        pascal.extend(c.to_uppercase());
                        capitalize = false;
                    } else {
                        pascal.push(c);
                    }
                }
                let hint = format!("{}{}", name, pascal);
                let field_doc = generate_docattr(field.description.as_deref());
                return match &field.maskoid {
                    Maskoid::Option(_) => {
                        // Call gen_type_expr on the _full_ Option maskoid rather than its inner, so
                        // Option(Option(...)) produces Option`<Wrapper>` rather than Option<Option<...>>.
                        let full_ty = self.gen_type_expr(&field.maskoid, &hint);
                        quote!{
                            #field_doc #frename #[
                                serde(skip_serializing_if = "Option::is_none", default)
                            ] pub #fident: #full_ty
                        }
                    },
                    other => {
                        let ty = self.gen_type_expr(other, &hint);
                        quote!{
                            #field_doc #frename pub #fident: #ty
                        }
                    },
                };
            }).collect();
            quote!{
                #doc #[
                    derive(::serde::Serialize, ::serde::Deserialize)
                ] #[serde(deny_unknown_fields)] pub struct #ident {
                    #(#field_tokens),
                    *
                }
            }
        }

        fn gen_tagged_union(
            &mut self,
            name: &str,
            variants: &BTreeMap<String, MaskoidField>,
            description: Option<&str>,
        ) -> TokenStream {
            let ident = format_ident!("{}", name);
            let doc = generate_docattr(description);
            let mut sorted_variants: Vec<_> = variants.iter().collect();
            sorted_variants.sort_by_key(|(k, _)| k.as_str());
            let variant_tokens: Vec<TokenStream> = sorted_variants.iter().map(|(vname, variant)| {
                let vident = to_ident(&vname.to_upper_camel_case());
                let vrename = rename_attr(vname, &vident);
                let variant_doc = generate_docattr(variant.description.as_deref());
                if matches!(variant.maskoid, Maskoid::Null(_)) {
                    return quote!{
                        #variant_doc #vrename #vident
                    };
                }
                let vty = self.gen_type_expr(&variant.maskoid, &format!("{}{}", name, vname));
                quote!{
                    #variant_doc #vrename #vident(#vty)
                }
            }).collect();
            quote!{
                #doc #[derive(::serde::Serialize, ::serde::Deserialize)] pub enum #ident {
                    #(#variant_tokens),
                    *
                }
            }
        }

        /// Returns a Rust type expression for the given maskoid. For Record and
        /// TaggedUnion, a helper type named after `hint` is added to extra_defs. For
        /// nested Option(Option(...)), a wrapper struct is added to extra_defs.
        fn gen_type_expr(&mut self, maskoid: &Maskoid, hint: &str) -> TokenStream {
            return match maskoid {
                Maskoid::Null(_) => quote!{
                    ()
                },
                Maskoid::String(_) | Maskoid::ConstString(_) => quote!{
                    String
                },
                Maskoid::Bool(_) => quote!{
                    bool
                },
                Maskoid::Int(_) => quote!{
                    i64
                },
                Maskoid::Float(_) => quote!{
                    f64
                },
                Maskoid::Any(_) => quote!{
                    ::serde_json::Value
                },
                Maskoid::Ref(r) => {
                    let ident = format_ident!("{}", &r.name);
                    quote!{
                        #ident
                    }
                },
                Maskoid::Option(el) => {
                    if matches!(el.element.as_ref(), Maskoid::Option(_)) {
                        // Nested options: the inner option is encoded as {"element": `<value>`}. Generate
                        // a wrapper struct so Option`<Wrapper>` correctly serialises to either null
                        // (None) or {"element": ...} (Some(Wrapper { element })).
                        let wrapper_name = self.fresh(&format!("{}Wrapper", hint));
                        let wrapper_ident = format_ident!("{}", wrapper_name);
                        let element_ty = self.gen_type_expr(&el.element, &format!("{}Inner", hint));
                        self.extra_defs.push(quote!{
                            #[derive(::serde::Serialize, ::serde::Deserialize)] pub struct #wrapper_ident {
                                pub value: #element_ty,
                            }
                        });
                        quote!{
                            Option <#wrapper_ident >
                        }
                    } else {
                        let inner_ty = self.gen_type_expr(&el.element, hint);
                        quote!{
                            Option <#inner_ty >
                        }
                    }
                },
                Maskoid::Set(el) => {
                    let inner_ty = self.gen_type_expr(&el.element, hint);
                    quote!{
                        Vec <#inner_ty >
                    }
                },
                Maskoid::List(el) => {
                    let inner_ty = self.gen_type_expr(&el.element, hint);
                    quote!{
                        Vec <#inner_ty >
                    }
                },
                Maskoid::StringMap(el) => {
                    let inner_ty = self.gen_type_expr(&el.element, hint);
                    quote!{
                        std::collections::HashMap < String,
                        #inner_ty >
                    }
                },
                Maskoid::Tuple(m) => {
                    let types: Vec<TokenStream> =
                        m
                            .elements
                            .iter()
                            .enumerate()
                            .map(|(i, field)| self.gen_type_expr(&field.maskoid, &format!("{}_{}", hint, i)))
                            .collect();

                    // Trailing comma so single-element tuples are unambiguous.
                    quote!{
                        (#(#types,) *)
                    }
                },
                Maskoid::Record(r) => {
                    let name = self.fresh(hint);
                    let def = self.gen_record(&name, &r.fields, r.description.as_deref());
                    self.extra_defs.push(def);
                    let ident = format_ident!("{}", name);
                    quote!{
                        #ident
                    }
                },
                Maskoid::TaggedUnion(u) => {
                    let name = self.fresh(hint);
                    let def = self.gen_tagged_union(&name, &u.variants, u.description.as_deref());
                    self.extra_defs.push(def);
                    let ident = format_ident!("{}", name);
                    quote!{
                        #ident
                    }
                },
            };
        }
    }

    let mut codegen = CodeGen {
        extra_defs: vec![],
        used: schema.bindings.keys().cloned().collect(),
    };
    let mut sorted_bindings: Vec<_> = schema.bindings.iter().collect();
    sorted_bindings.sort_by_key(|(k, _)| k.as_str());
    let binding_defs: Vec<TokenStream> = sorted_bindings.iter().map(|(name, maskoid)| {
        let name = name.as_str();
        let ident = format_ident!("{}", name);
        let doc = generate_docattr(maskoid.description());
        return match maskoid {
            Maskoid::Record(r) => codegen.gen_record(name, &r.fields, r.description.as_deref()),
            Maskoid::TaggedUnion(u) => codegen.gen_tagged_union(name, &u.variants, u.description.as_deref()),
            other => {
                let ty = codegen.gen_type_expr(other, name);
                quote!{
                    #doc pub type #ident = #ty;
                }
            },
        };
    }).collect();
    let all: Vec<TokenStream> = codegen.extra_defs.into_iter().chain(binding_defs).collect();
    return quote!{
        #(#all) *
    };
}
