//! Parsing for the structured `mocha_jvm::try_catch!` macro.

use syn::{
    Block, Ident, Token, Type, parenthesized,
    parse::{Parse, ParseStream},
    spanned::Spanned,
};

pub(super) struct TryCatchInput {
    pub(super) body: Block,
    pub(super) catches: Vec<TryCatchClause>,
    pub(super) finally: Option<Block>,
}

pub(super) struct TryCatchClause {
    pub(super) name: Ident,
    pub(super) ty: Type,
    pub(super) body: Block,
}

impl Parse for TryCatchInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        input.parse::<Token![try]>()?;
        let body: Block = input.parse()?;
        let mut catches = Vec::new();
        let mut finally = None;
        while !input.is_empty() {
            let clause: Ident = input.parse()?;
            match clause.to_string().as_str() {
                "catch" => {
                    if finally.is_some() {
                        return Err(syn::Error::new_spanned(
                            clause,
                            "`catch` cannot appear after `finally`",
                        ));
                    }
                    let content;
                    parenthesized!(content in input);
                    let name: Ident = content.parse()?;
                    content.parse::<Token![:]>()?;
                    let ty: Type = content.parse()?;
                    if content.peek(Token![,]) {
                        let _: Token![,] = content.parse()?;
                    }
                    if !content.is_empty() {
                        return Err(content.error("expected `)` after catch binding"));
                    }
                    let catch_body: Block = input.parse()?;
                    catches.push(TryCatchClause {
                        name,
                        ty,
                        body: catch_body,
                    });
                }
                "finally" => {
                    if finally.is_some() {
                        return Err(syn::Error::new_spanned(
                            clause,
                            "duplicate `finally` clause",
                        ));
                    }
                    finally = Some(input.parse()?);
                    if !input.is_empty() {
                        return Err(input.error("`finally` must be the last clause"));
                    }
                }
                other => {
                    return Err(syn::Error::new_spanned(
                        clause,
                        format!("expected `catch` or `finally`, found `{other}`"),
                    ));
                }
            }
        }
        if catches.is_empty() && finally.is_none() {
            return Err(syn::Error::new(
                body.span(),
                "`try_catch!` requires at least one `catch` or `finally` clause",
            ));
        }
        Ok(Self {
            body,
            catches,
            finally,
        })
    }
}
