use serde_json::json;

use super::{
    index::{ClassRecord, index, lookup, normalize},
    request::QueryRequest,
};

pub(super) fn class(request: &QueryRequest) -> Result<String, String> {
    let name = class_name(request)?;
    let records = lookup(&name, request.loader_id);
    Ok(json!({
        "name": name,
        "exists": !records.is_empty(),
        "loaders": records.iter().map(|record| record.loader_id.to_string()).collect::<Vec<_>>(),
        "records": records.iter().map(record_json).collect::<Vec<_>>(),
    })
    .to_string())
}

pub(super) fn method(request: &QueryRequest) -> Result<String, String> {
    let name = class_name(request)?;
    let method_name = request
        .method
        .as_deref()
        .ok_or_else(|| "method query requires `method`".to_string())?;
    let records = lookup(&name, request.loader_id);
    let mut matches = Vec::new();
    for record in &records {
        let Some(info) = &record.info else {
            continue;
        };
        for method in &info.methods {
            if method.name != method_name {
                continue;
            }
            if request
                .descriptor
                .as_ref()
                .is_some_and(|descriptor| descriptor != &method.descriptor)
            {
                continue;
            }
            matches.push(json!({
                "loader_id": record.loader_id.to_string(),
                "name": method.name,
                "descriptor": method.descriptor,
                "access": method.access_flags,
                "static": method.access_flags & 0x0008 != 0,
            }));
        }
    }
    Ok(json!({
        "class": name,
        "exists": !matches.is_empty(),
        "methods": matches,
    })
    .to_string())
}

pub(super) fn field(request: &QueryRequest) -> Result<String, String> {
    let name = class_name(request)?;
    let field_name = request
        .field
        .as_deref()
        .ok_or_else(|| "field query requires `field`".to_string())?;
    let records = lookup(&name, request.loader_id);
    let mut matches = Vec::new();
    for record in &records {
        let Some(info) = &record.info else {
            continue;
        };
        for field in &info.fields {
            if field.name != field_name {
                continue;
            }
            if request
                .descriptor
                .as_ref()
                .is_some_and(|descriptor| descriptor != &field.descriptor)
            {
                continue;
            }
            matches.push(json!({
                "loader_id": record.loader_id.to_string(),
                "name": field.name,
                "descriptor": field.descriptor,
                "access": field.access_flags,
            }));
        }
    }
    Ok(json!({
        "class": name,
        "exists": !matches.is_empty(),
        "fields": matches,
    })
    .to_string())
}

pub(super) fn classes() -> Result<String, String> {
    let classes = index().classes()?;
    Ok(json!({
        "classes": classes
            .iter()
            .map(|(name, loaders)| json!({
                "name": name,
                "loaders": loaders.iter().map(u64::to_string).collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
    })
    .to_string())
}

fn class_name(request: &QueryRequest) -> Result<String, String> {
    request
        .class
        .as_deref()
        .or(request.name.as_deref())
        .map(normalize)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "query requires `class` or `name`".to_string())
}

fn record_json(record: &ClassRecord) -> serde_json::Value {
    let Some(info) = &record.info else {
        return json!({
            "loader_id": record.loader_id.to_string(),
            "source": record.source,
            "metadata_available": false,
        });
    };
    json!({
        "loader_id": record.loader_id.to_string(),
        "source": record.source,
        "metadata_available": true,
        "major": info.major_version,
        "minor": info.minor_version,
        "access": info.access_flags,
        "super": info.super_class_name,
        "interfaces": info.interfaces,
        "fields": info.fields.iter().map(|field| json!({
            "name": field.name,
            "descriptor": field.descriptor,
            "access": field.access_flags,
        })).collect::<Vec<_>>(),
        "methods": info.methods.iter().map(|method| json!({
            "name": method.name,
            "descriptor": method.descriptor,
            "access": method.access_flags,
            "static": method.access_flags & 0x0008 != 0,
        })).collect::<Vec<_>>(),
    })
}
