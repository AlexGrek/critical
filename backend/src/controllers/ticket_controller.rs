use std::{collections::HashSet, sync::Arc};

use async_trait::async_trait;
use crit_shared::data_models::{Ticket, TicketFieldDef, TicketFieldType, TicketTypeDef};
use crit_shared::util_models::Permissions;
use serde_json::{Value, json};

use super::gitops_controller::{
    KindController, ScopedAclParent, inject_create_defaults, standard_to_external,
    standard_to_internal, strip_unknown_fields,
};
use super::ticket_group_controller::{composite_key, validate_ticket_group_id};
use crate::{db::ArangoDb, error::AppError, middleware::auth::Auth};

const WRITE_FIELDS: &[&str] = &[
    "id", "project", "ticket_group", "ticket_type", "title", "description", "status",
    "priority", "assignee", "fields", "labels", "annotations", "state",
];
const LIST_FIELDS: &[&str] = &[
    "_key", "project", "ticket_group", "ticket_type", "title", "status", "status_category",
    "priority", "assignee", "labels",
];

pub struct TicketController {
    db: Arc<ArangoDb>,
}

impl TicketController {
    pub fn new(db: Arc<ArangoDb>) -> Self {
        Self { db }
    }
}

#[async_trait]
impl KindController for TicketController {
    async fn can_read(&self, _: &str, _: Option<&Value>) -> Result<bool, AppError> {
        Ok(false)
    }

    async fn can_write(&self, _: &str, _: Option<&Value>) -> Result<bool, AppError> {
        Ok(false)
    }

    fn is_scoped(&self) -> bool {
        true
    }

    fn scoped_fetch_permission(&self) -> Permissions {
        Permissions::FETCH
    }

    fn read_permission_bits(&self) -> u8 {
        Permissions::LIST.bits()
    }

    fn project_acl_scope(&self) -> Option<&'static str> {
        Some("ticketgroups")
    }

    fn uses_resource_acl(&self) -> bool {
        true
    }

    fn scoped_acl_parent(&self) -> Option<ScopedAclParent> {
        Some(ScopedAclParent { collection: "ticketgroups", key_field: "ticket_group_key" })
    }

    fn scoped_parent_key(&self, project: &str, doc: &Value) -> Option<String> {
        let code = validate_ticket_group_id(doc["ticket_group"].as_str()?).ok()?;
        Some(composite_key(project, code))
    }

    fn scoped_db_key(&self, project: &str, id: &str) -> String {
        composite_key(project, id)
    }

    fn list_projection_fields(&self) -> Option<&'static [&'static str]> {
        Some(LIST_FIELDS)
    }

    fn prepare_create(&self, body: &mut Value, user_id: &str) {
        if let Some(obj) = body.as_object_mut() {
            obj.remove("state");
        }
        inject_create_defaults(body, user_id);
    }

    async fn prepare_scoped_write(
        &self,
        body: &mut Value,
        existing: Option<&Value>,
        parent: Option<&Value>,
    ) -> Result<(), AppError> {
        let parent = parent.ok_or_else(|| AppError::not_found("ticket group"))?;
        strip_unknown_fields(body, WRITE_FIELDS);
        let input = body.as_object_mut().ok_or_else(|| AppError::validation("expected a ticket object"))?;

        if let Some(existing) = existing {
            for field in ["ticket_group", "ticket_type"] {
                if let Some(value) = input.get(field) {
                    let matches = if field == "ticket_group" {
                        value.as_str().and_then(|id| validate_ticket_group_id(id).ok())
                            == existing[field].as_str().and_then(|id| validate_ticket_group_id(id).ok())
                    } else {
                        value == &existing[field]
                    };
                    if !matches {
                        return Err(AppError::validation(format!("{field} is immutable")));
                    }
                }
            }
            input.insert("ticket_group".into(), existing["ticket_group"].clone());
            for &key in WRITE_FIELDS {
                if let Some(value) = existing.get(key) {
                    input.entry(key).or_insert_with(|| value.clone());
                }
            }
        }

        let code = validate_ticket_group_id(required_text(body, "ticket_group")?)
            .map_err(AppError::validation)?.to_owned();
        let type_name = required_text(body, "ticket_type")?;
        let workflow: TicketTypeDef = if let Some(existing) = existing {
            serde_json::from_value(existing["workflow"].clone())?
        } else {
            let mut definitions = parent["ticket_types"].as_array().into_iter().flatten()
                .filter(|definition| definition["name"].as_str() == Some(type_name));
            let definition = definitions.next().ok_or_else(|| AppError::validation("unknown ticket_type"))?;
            if definitions.next().is_some() {
                return Err(AppError::validation("ticket_type must identify a unique definition"));
            }
            serde_json::from_value(definition.clone())
                .map_err(|err| AppError::validation(format!("invalid ticket type definition: {err}")))?
        };

        if let Some(status) = workflow.statuses.first() {
            if body.get("status").is_none() {
                body["status"] = json!(status.name);
            }
        }

        let status_name = required_text(body, "status")?;
        let mut statuses = workflow.statuses.iter().filter(|status| status.name == status_name);
        let status = statuses.next().ok_or_else(|| AppError::validation("status is outside the ticket workflow"))?;
        if statuses.next().is_some() {
            return Err(AppError::validation("status must identify a unique workflow step"));
        }
        body["status_category"] = json!(status.category);
        body["title"] = json!(required_text(body, "title")?.trim());
        body["ticket_group"] = json!(format!("tg_{code}"));
        body["ticket_group_key"] = parent["_key"].clone();

        if body.get("priority").is_none() {
            body["priority"] = json!("medium");
        }
        if body.get("fields").is_none() {
            body["fields"] = json!({});
        }
        validate_fields(&body["fields"], &workflow.fields)?;

        if let Some(assignee) = body.get("assignee").filter(|value| !value.is_null()) {
            let id = assignee.as_str().filter(|id| id.starts_with("u_") && id.len() > 2)
                .ok_or_else(|| AppError::validation("assignee must be a user ID"))?;
            let changed = existing.is_none_or(|doc| doc.get("assignee") != Some(assignee));
            if changed && self.db.generic_get("users", id).await?.is_none() {
                return Err(AppError::validation("unknown assignee"));
            }
        }

        body["workflow"] = serde_json::to_value(workflow)?;
        let requested = match body.get("id") {
            Some(id) => Some(parse_id(id, &code)?),
            None => None,
        };

        // Validate the complete shape before reserving an ID.
        let mut candidate = body.clone();
        candidate["id"] = json!(format!("{code}-{}", requested.unwrap_or(1)));
        validated_document(candidate)?;

        if existing.is_none() {
            let group_key = parent["_key"].as_str().ok_or_else(|| AppError::not_found("ticket group"))?;
            let number = self.db.reserve_ticket_number(group_key, requested).await?
                .ok_or_else(|| AppError::conflict("ticket group unavailable or ticket sequence exhausted"))?;
            body["id"] = json!(format!("{code}-{number}"));
        }

        Ok(())
    }

    fn to_internal(&self, body: Value, _: &Auth) -> Result<Value, AppError> {
        validated_document(body)
    }

    fn to_external(&self, doc: Value) -> Value {
        let project = doc["project"].as_str().unwrap_or_default();
        let id = doc["_key"].as_str()
            .and_then(|key| key.strip_prefix(project)?.strip_prefix("__"))
            .map(str::to_owned);
        let mut out = standard_to_external(doc);
        if let Some(obj) = out.as_object_mut() {
            obj.remove("ticket_group_key");
            if let Some(id) = id {
                obj.insert("id".into(), json!(id));
            }
        }
        out
    }
}

fn validated_document(mut body: Value) -> Result<Value, AppError> {
    let key = composite_key(required_text(&body, "project")?, required_text(&body, "id")?);
    body["id"] = json!(key);
    let ticket: Ticket = serde_json::from_value(standard_to_internal(body))
        .map_err(|err| AppError::validation(format!("invalid ticket: {err}")))?;
    Ok(serde_json::to_value(ticket)?)
}

fn required_text<'a>(body: &'a Value, field: &str) -> Result<&'a str, AppError> {
    body[field].as_str().filter(|value| !value.trim().is_empty())
        .ok_or_else(|| AppError::validation(format!("{field} is required")))
}

fn parse_id(id: &Value, code: &str) -> Result<u32, AppError> {
    let number = id.as_str().and_then(|id| id.strip_prefix(code)?.strip_prefix('-'))
        .filter(|number| !number.starts_with('0') && number.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|number| number.parse::<u32>().ok())
        .filter(|number| (1..=2_147_483_647).contains(number));
    number.ok_or_else(|| AppError::validation(format!("id must be {code}-<positive ticket number>")))
}

fn validate_fields(value: &Value, definitions: &[TicketFieldDef]) -> Result<(), AppError> {
    let fields = value.as_object().ok_or_else(|| AppError::validation("fields must be a mapping"))?;
    let mut names = HashSet::new();
    for def in definitions {
        if !names.insert(def.name.as_str()) {
            return Err(AppError::validation(format!("duplicate field definition: {}", def.name)));
        }
        let Some(value) = fields.get(&def.name) else {
            if def.required {
                return Err(AppError::validation(format!("missing required field: {}", def.name)));
            }
            continue;
        };
        let selected = |value: &Value| value.as_str().is_some_and(|s| def.options.iter().any(|option| option == s));
        let valid = match def.field_type {
            TicketFieldType::Text => value.as_str().is_some_and(|s| !def.required || !s.trim().is_empty()),
            TicketFieldType::Number => value.is_number(),
            TicketFieldType::Boolean => value.is_boolean(),
            TicketFieldType::Date => value.as_str().is_some_and(|date| {
                chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                    .is_ok_and(|parsed| parsed.format("%Y-%m-%d").to_string() == date)
            }),
            TicketFieldType::User => value.as_str().is_some_and(|id| {
                ["u_", "g_", "sa_", "pa_"].iter()
                    .any(|prefix| id.strip_prefix(prefix).is_some_and(|suffix| !suffix.is_empty() && !suffix.contains(char::is_whitespace)))
            }),
            TicketFieldType::SingleSelect => selected(value),
            TicketFieldType::MultiSelect => value.as_array().is_some_and(|items| {
                (!def.required || !items.is_empty()) && items.iter().all(selected)
            }),
        };
        if !valid {
            return Err(AppError::validation(format!("invalid value for field: {}", def.name)));
        }
    }
    if let Some(unknown) = fields.keys().find(|key| !names.contains(key.as_str())) {
        return Err(AppError::validation(format!("unknown field: {unknown}")));
    }
    Ok(())
}
