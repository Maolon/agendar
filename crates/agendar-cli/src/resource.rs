use agendar_core::error::{AgendarError, Result};
use agendar_core::model::{ResourceChange, invalid_resource};
use serde_json::json;

pub fn xml(bytes: &[u8]) -> Result<ResourceChange> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| invalid_resource())?
        .trim();
    if text.contains("<!") || text.contains("<?") || !text.ends_with("/>") {
        return Err(invalid_resource());
    }
    let doc = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            nodes_limit: 4,
            ..Default::default()
        },
    )
    .map_err(|_| invalid_resource())?;
    let root = doc.root_element();
    if !root.has_tag_name("resource") || root.has_children() || root.namespaces().next().is_some() {
        return Err(invalid_resource());
    }
    let mut input = json!({"action":{}});
    for attr in root.attributes() {
        let name = attr.name();
        let value = attr.value();
        match name {
            "meter" | "base" | "reason" => input[name] = json!(value),
            "attempt" => input["action"]["scope"]["attempt"] = json!(value),
            "amount" => {
                input["action"]["scope"]["amount"] =
                    json!(value.parse::<u64>().map_err(|_| invalid_resource())?)
            }
            "remaining" | "planned" | "total" => {
                input["action"][name] = json!(value.parse::<u64>().map_err(|_| invalid_resource())?)
            }
            _ => input["action"][name] = json!(value),
        }
    }
    let change: ResourceChange = serde_json::from_value(input).map_err(|error| {
        AgendarError::validation_at(
            "/change",
            "resource_shape",
            format!("The resource element has an unexpected shape: {error}."),
        )
    })?;
    change.validate(false)?;
    Ok(change)
}

#[test]
fn one_inert_declaration() {
    let good = r#"<resource meter="cu-1" reason="train" kind="declare" label="GPU" unit="CU" window="lifetime" access="CLI" capability="train"/>"#;
    assert_eq!(xml(good.as_bytes()).unwrap().meter, "cu-1");
    for bad in [
        good.replace("CLI", "/tmp/key"),
        good.replace("CLI", "sk-secret"),
        good.replace("/>", " run='code'/>"),
        format!("<!DOCTYPE resource>{good}"),
        good.replace("/>", "><code/></resource>"),
    ] {
        assert!(xml(bad.as_bytes()).is_err());
    }
}
