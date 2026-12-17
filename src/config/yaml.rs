use std::path::Path;

use saphyr::{LoadableYamlNode, Scalar, Yaml};
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value};

use crate::error::{Result, SbError};

fn invalid(path: &Path, detail: impl std::fmt::Display) -> SbError {
    SbError::msg(format!("无法解析 {}: {detail}", path.display()))
}

fn merge_mapping(out: &mut Map<String, Value>, node: &Yaml<'_>, path: &Path) -> Result<()> {
    let Some(source) = node.as_mapping() else {
        return Err(invalid(path, "合并键 << 的值必须是映射或映射列表"));
    };
    // 先在本层展开（显式键覆盖嵌套合并键），再整体并入目标，目标已有的键优先
    let mut merged = Map::new();
    for (key, value) in source {
        let Some(name) = key.as_str() else {
            return Err(invalid(path, "映射的键必须是字符串"));
        };
        if name == "<<" {
            apply_merge(&mut merged, value, path)?;
            continue;
        }
        merged.insert(name.to_string(), convert(value, path)?);
    }
    for (name, value) in merged {
        out.entry(name).or_insert(value);
    }
    Ok(())
}

// 标准 YAML merge 语义：当前映射的显式键优先，合并列表内靠前的映射优先于靠后的
fn apply_merge(out: &mut Map<String, Value>, value: &Yaml<'_>, path: &Path) -> Result<()> {
    match value {
        Yaml::Mapping(_) => merge_mapping(out, value, path),
        Yaml::Sequence(items) => {
            for item in items {
                merge_mapping(out, item, path)?;
            }
            Ok(())
        }
        _ => Err(invalid(path, "合并键 << 的值必须是映射或映射列表")),
    }
}

fn convert(node: &Yaml<'_>, path: &Path) -> Result<Value> {
    match node {
        Yaml::Mapping(mapping) => {
            let mut out = Map::new();
            for (key, value) in mapping {
                let Some(name) = key.as_str() else {
                    return Err(invalid(path, "映射的键必须是字符串"));
                };
                if name == "<<" {
                    apply_merge(&mut out, value, path)?;
                    continue;
                }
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

fn load_document(path: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(path).map_err(|error| invalid(path, error))?;
    let documents = Yaml::load_from_str(&text).map_err(|error| invalid(path, error))?;
    if documents.len() > 1 {
        return Err(invalid(path, "只允许单个 YAML 文档"));
    }
    match documents.first() {
        Some(document) if document.is_null() => Ok(Value::Null),
        Some(document) => convert(document, path),
        None => Ok(Value::Null),
    }
}

pub fn load_value(path: &Path) -> Result<Value> {
    let value = load_document(path)?;
    if value.is_null() {
        return Ok(Value::Object(Map::new()));
    }
    if !value.is_object() {
        return Err(invalid(path, "顶层必须是映射"));
    }
    Ok(value)
}

pub fn load_as<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_value(load_value(path)?).map_err(|error| invalid(path, error))
}

pub fn canonical_json(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(&load_document(path)?)?;
    bytes.push(b'\n');
    Ok(bytes)
}
