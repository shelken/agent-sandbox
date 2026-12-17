use std::path::Path;

use saphyr::{LoadableYamlNode, Scalar, Yaml};
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value};

use crate::error::{Result, SbError};

fn invalid(path: &Path, detail: impl std::fmt::Display) -> SbError {
    SbError::msg(format!("无法解析 {}: {detail}", path.display()))
}

fn convert(node: &Yaml<'_>, path: &Path) -> Result<Value> {
    match node {
        Yaml::Mapping(mapping) => {
            let mut out = Map::new();
            for (key, value) in mapping {
                let Some(name) = key.as_str() else {
                    return Err(invalid(path, "映射的键必须是字符串"));
                };
                out.insert(name.to_string(), convert(value, path)?);
            }
            Ok(Value::Object(out))
        }
        Yaml::Sequence(items) => {
            let converted = items
                .iter()
                .map(|item| convert(item, path))
                .collect::<Result<Vec<_>>>()?;
            Ok(Value::Array(converted))
        }
        Yaml::Value(Scalar::Null) => Ok(Value::Null),
        Yaml::Value(Scalar::Boolean(flag)) => Ok(Value::Bool(*flag)),
        Yaml::Value(Scalar::Integer(number)) => Ok(Value::Number((*number).into())),
        Yaml::Value(Scalar::FloatingPoint(number)) => Number::from_f64(number.into_inner())
            .map(Value::Number)
            .ok_or_else(|| invalid(path, "不支持的浮点数")),
        Yaml::Value(Scalar::String(text)) => Ok(Value::String(text.to_string())),
        Yaml::Tagged(_, inner) => convert(inner, path),
        _ => Err(invalid(path, "不支持的 YAML 节点")),
    }
}

pub fn load_value(path: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(path).map_err(|error| invalid(path, error))?;
    let documents = Yaml::load_from_str(&text).map_err(|error| invalid(path, error))?;
    if documents.len() > 1 {
        return Err(invalid(path, "只允许单个 YAML 文档"));
    }
    let value = match documents.first() {
        None => Value::Object(Map::new()),
        Some(document) if document.is_null() => Value::Object(Map::new()),
        Some(document) => convert(document, path)?,
    };
    match value {
        Value::Object(_) => Ok(value),
        _ => Err(invalid(path, "顶层必须是映射")),
    }
}

pub fn load_as<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_value(load_value(path)?).map_err(|error| invalid(path, error))
}

pub fn canonical_json(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(&load_value(path)?)?;
    bytes.push(b'\n');
    Ok(bytes)
}
