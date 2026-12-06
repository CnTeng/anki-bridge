use std::collections::BTreeMap;

use anki::collection::Collection;
use anki::decks::{Deck, DeckId, NativeDeckName};
use anki::error::OrNotFound;
use anki::notes::{Note as AnkiNote, NoteId};
pub use anki::notetype::NotetypeSchema11;
use anki::notetype::{Notetype, NotetypeId};
use anki::services::{CardsService, DecksService};
use anki_proto::{cards, decks, notes};
use axum::http::StatusCode;
use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Value, json};

use crate::error::ApiError;

pub struct Engine<'a> {
    collection: &'a mut Collection,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateNoteRequest {
    pub notetype_id: i64,
    pub deck_id: i64,
    pub fields: BTreeMap<String, String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub allow_duplicate: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateNoteRequest {
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    pub tags: Option<Vec<String>>,
}

/// REST view of the official note, with field names and generated card IDs.
#[derive(Debug)]
pub struct NoteResponse {
    pub note: AnkiNote,
    pub card_ids: Vec<i64>,
    field_names: Vec<String>,
}

impl Serialize for NoteResponse {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let fields: BTreeMap<_, _> = self.field_names.iter().zip(self.note.fields()).collect();
        let mut response = serializer.serialize_struct("NoteResponse", 5)?;
        response.serialize_field("id", &self.note.id.0)?;
        response.serialize_field("notetype_id", &self.note.notetype_id.0)?;
        response.serialize_field("fields", &fields)?;
        response.serialize_field("tags", &self.note.tags)?;
        response.serialize_field("card_ids", &self.card_ids)?;
        response.end()
    }
}

impl<'a> Engine<'a> {
    pub fn from_collection(collection: &'a mut Collection) -> Self {
        Self { collection }
    }

    fn with_collection<T>(
        &mut self,
        operation: impl FnOnce(&mut Collection) -> anki::error::Result<T>,
    ) -> Result<T, ApiError> {
        operation(self.collection)
            .map_err(|error| ApiError::from_anki(error.into_protobuf(self.collection.tr())))
    }

    pub fn notetypes(&mut self) -> Result<Value, ApiError> {
        let types = self.with_collection(|col| col.get_all_notetypes())?;
        let entries: Vec<_> = types
            .iter()
            .map(|notetype| {
                let fields: Vec<_> = notetype.fields.iter().map(|field| &field.name).collect();
                json!({"id": notetype.id.0, "name": notetype.name, "fields": fields})
            })
            .collect();
        Ok(json!({"notetypes": entries}))
    }

    fn field_names(&mut self, id: i64) -> Result<Vec<String>, ApiError> {
        self.with_collection(|col| {
            let ntid = NotetypeId(id);
            let notetype = col.get_notetype(ntid)?.or_not_found(ntid)?;
            Ok(notetype
                .fields
                .iter()
                .map(|field| field.name.clone())
                .collect())
        })
    }

    pub fn notetype(&mut self, id: i64) -> Result<NotetypeSchema11, ApiError> {
        self.with_collection(|col| {
            let notetype = col.get_notetype(NotetypeId(id))?.or_not_found(id)?;
            Ok((*notetype).clone().into())
        })
    }

    pub fn create_notetype(
        &mut self,
        request: NotetypeSchema11,
    ) -> Result<NotetypeSchema11, ApiError> {
        let mut notetype: Notetype = request.into();
        notetype.id = NotetypeId(0);
        self.with_collection(|col| col.add_notetype(&mut notetype, false))?;
        self.notetype(notetype.id.0)
    }

    pub fn update_notetype(
        &mut self,
        id: i64,
        request: NotetypeSchema11,
    ) -> Result<NotetypeSchema11, ApiError> {
        let mut notetype: Notetype = request.into();
        if notetype.id != NotetypeId(id) {
            return Err(ApiError::invalid("Notetype id must match the URL"));
        }
        self.with_collection(|col| col.update_notetype(&mut notetype, false))?;
        self.notetype(id)
    }

    pub fn delete_notetype(&mut self, id: i64) -> Result<(), ApiError> {
        self.with_collection(|col| {
            col.get_notetype(NotetypeId(id))?.or_not_found(id)?;
            col.remove_notetype(NotetypeId(id))
        })?;
        Ok(())
    }

    pub fn decks(&mut self) -> Result<Value, ApiError> {
        let decks = self.with_collection(|col| col.get_all_normal_deck_names(false))?;
        Ok(
            json!({"decks": decks.into_iter().map(|(id, name)| json!({"id":id.0,"name":name})).collect::<Vec<_>>()}),
        )
    }

    pub fn deck_overview(&mut self) -> Result<Value, ApiError> {
        let decks = self.with_collection(|col| col.get_all_normal_deck_names(false))?;
        let mut counts = BTreeMap::<i64, i64>::new();
        {
            let db = self.collection.storage.db();
            let mut stmt = db
                .prepare("SELECT did, COUNT(*) FROM cards GROUP BY did")
                .map_err(db_err)?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
                .map_err(db_err)?;
            for row in rows {
                let (did, count) = row.map_err(db_err)?;
                counts.insert(did, count);
            }
        }
        let total_notes: i64 = self
            .collection
            .storage
            .db()
            .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
            .map_err(db_err)?;
        let total_cards: i64 = counts.values().sum();
        let list: Vec<_> = decks
            .into_iter()
            .map(|(id, name)| {
                json!({
                    "id": id.0,
                    "name": name,
                    "card_count": counts.get(&id.0).copied().unwrap_or(0),
                })
            })
            .collect();
        Ok(json!({
            "total_notes": total_notes,
            "total_cards": total_cards,
            "decks": list,
        }))
    }

    pub fn create_deck(&mut self, name: String) -> Result<Value, ApiError> {
        if name.trim().is_empty() {
            return Err(ApiError::invalid("Deck name must not be empty"));
        }
        let mut deck = Deck::new_normal();
        deck.name = NativeDeckName::from_human_name(name);
        self.with_collection(|col| col.add_deck(&mut deck))?;
        Ok(json!({"id": deck.id.0}))
    }

    pub fn delete_deck(&mut self, id: i64) -> Result<(), ApiError> {
        if id == 1 {
            return Err(ApiError::invalid("The default deck cannot be deleted"));
        }
        let _ = self.with_collection(|col| {
            col.get_deck(DeckId(id))?.or_not_found(id)?;
            DecksService::remove_decks(col, decks::DeckIds { dids: vec![id] })
        })?;
        Ok(())
    }

    fn get_note(&mut self, id: i64) -> Result<AnkiNote, ApiError> {
        self.with_collection(|col| col.storage.get_note(NoteId(id))?.or_not_found(id))
    }

    pub fn note(&mut self, id: i64) -> Result<NoteResponse, ApiError> {
        let note = self.get_note(id)?;
        let field_names = self.field_names(note.notetype_id.0)?;
        let cards = self
            .with_collection(|col| col.storage.all_card_ids_of_note_in_template_order(note.id))?;
        Ok(NoteResponse {
            note,
            field_names,
            card_ids: cards.into_iter().map(|id| id.0).collect(),
        })
    }

    fn set_fields(
        &mut self,
        note: &mut AnkiNote,
        fields: BTreeMap<String, String>,
        all_required: bool,
    ) -> Result<(), ApiError> {
        let names = self.field_names(note.notetype_id.0)?;
        if all_required && fields.len() != names.len() {
            return Err(ApiError::invalid(format!(
                "Expected fields: {}",
                names.join(", ")
            )));
        }
        for (name, value) in fields {
            let index = names
                .iter()
                .position(|n| n == &name)
                .ok_or_else(|| ApiError::invalid(format!("Unknown field: {name}")))?;
            self.with_collection(|_| note.set_field(index, value))?;
        }
        Ok(())
    }

    pub fn add_note(&mut self, request: CreateNoteRequest) -> Result<NoteResponse, ApiError> {
        let mut note = self.with_collection(|col| {
            let ntid = NotetypeId(request.notetype_id);
            Ok(col.get_notetype(ntid)?.or_not_found(ntid)?.new_note())
        })?;
        self.set_fields(&mut note, request.fields, true)?;
        note.tags = request.tags;
        let check = self.with_collection(|col| col.note_fields_check(&note))?;
        use notes::note_fields_check_response::State;
        match check {
            State::Duplicate if !request.allow_duplicate => {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "duplicate_note",
                    "A note with the same first field already exists",
                ));
            }
            State::Empty => return Err(ApiError::invalid("The first field must not be empty")),
            State::MissingCloze => {
                return Err(ApiError::invalid(
                    "A cloze note must contain a cloze deletion",
                ));
            }
            _ => (),
        }
        self.with_collection(|col| col.add_note(&mut note, DeckId(request.deck_id)))?;
        self.note(note.id.0)
    }

    pub fn update_note(
        &mut self,
        id: i64,
        request: UpdateNoteRequest,
    ) -> Result<NoteResponse, ApiError> {
        let mut note = self.get_note(id)?;
        self.set_fields(&mut note, request.fields, false)?;
        if let Some(tags) = request.tags {
            note.tags = tags;
        }
        self.with_collection(|col| col.update_note(&mut note))?;
        self.note(id)
    }

    pub fn delete_note(&mut self, id: i64) -> Result<Value, ApiError> {
        self.get_note(id)?;
        self.with_collection(|col| col.remove_notes(&[NoteId(id)]))?;
        Ok(json!({"deleted":id}))
    }

    pub fn search(
        &mut self,
        query: String,
        offset: usize,
        limit: usize,
    ) -> Result<Value, ApiError> {
        if !(1..=1000).contains(&limit) {
            return Err(ApiError::invalid("limit must be between 1 and 1000"));
        }
        let ids = self.with_collection(|col| col.search_notes_unordered(query.as_str()))?;
        Ok(
            json!({"total":ids.len(),"note_ids":ids.into_iter().skip(offset).take(limit).map(|id| id.0).collect::<Vec<_>>()}),
        )
    }

    pub fn card(&mut self, id: i64) -> Result<Value, ApiError> {
        // Scheduling fields are private on Card; the public service exposes them.
        let card =
            self.with_collection(|col| CardsService::get_card(col, cards::CardId { cid: id }))?;
        Ok(
            json!({"id":card.id,"note_id":card.note_id,"deck_id":card.deck_id,"template_index":card.template_idx,"queue":card.queue,"due":card.due,"interval":card.interval,"reps":card.reps,"lapses":card.lapses}),
        )
    }

    pub fn word_memory(&mut self, word: String) -> Result<Value, ApiError> {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            return Ok(json!({ "found": false, "notes": [] }));
        }
        let rows: Vec<(i64, i64, i64, i64, i64, i64)> = {
            let db = self.collection.storage.db();
            let mut stmt = db
                .prepare(
                    "SELECT n.id, c.type, c.queue, c.ivl, c.reps, c.lapses
                     FROM notes n
                     JOIN cards c ON c.nid = n.id
                     WHERE lower(trim(n.sfld)) = lower(?1)
                     ORDER BY c.reps DESC, c.ivl DESC, c.id ASC
                     LIMIT 32",
                )
                .map_err(db_err)?;
            let mapped = stmt
                .query_map([trimmed], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })
                .map_err(db_err)?;
            let mut seen = std::collections::HashSet::new();
            let mut out = Vec::new();
            for row in mapped {
                let item = row.map_err(db_err)?;
                if seen.insert(item.0) {
                    out.push(item);
                    if out.len() >= 10 {
                        break;
                    }
                }
            }
            out
        };

        if rows.is_empty() {
            return Ok(json!({ "found": false, "notes": [] }));
        }

        let mut notes = Vec::with_capacity(rows.len());
        for (note_id, card_type, queue, ivl, reps, lapses) in rows {
            let state = if queue == -1 {
                "suspended"
            } else {
                match card_type {
                    0 => "new",
                    1 => "learning",
                    3 => "relearning",
                    2 if ivl >= 21 => "mature",
                    2 => "young",
                    _ => "new",
                }
            };
            let interval_days = if card_type == 2 && ivl > 0 { ivl } else { 0 };

            let note = self.note(note_id)?;
            let context_field = note
                .field_names
                .iter()
                .zip(note.note.fields())
                .find(|(name, _)| name.eq_ignore_ascii_case("context"))
                .map(|(_, value)| value.clone());
            let definition_text = extract_definition_text(&note.field_names, note.note.fields());

            notes.push(json!({
                "note_id": note_id,
                "state": state,
                "interval_days": interval_days,
                "reps": reps,
                "lapses": lapses,
                "definition_text": definition_text,
                "has_context_field": context_field.is_some(),
                "context": context_field,
            }));
        }

        Ok(json!({
            "found": true,
            "notes": notes,
        }))
    }

    pub fn existing_word_set(&mut self) -> Result<std::collections::HashSet<String>, ApiError> {
        let db = self.collection.storage.db();
        let mut stmt = db
            .prepare("SELECT DISTINCT lower(trim(sfld)) FROM notes")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(db_err)?;
        let mut set = std::collections::HashSet::new();
        for row in rows {
            set.insert(row.map_err(db_err)?);
        }
        Ok(set)
    }

    pub fn insights(&mut self, year: Option<i32>) -> Result<Value, ApiError> {
        let db = self.collection.storage.db();

        let current_year: i32 = db
            .query_row(
                "SELECT CAST(strftime('%Y', 'now', 'localtime') AS INTEGER)",
                [],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        let selected_year = year.unwrap_or(current_year);
        if !(1970..=2100).contains(&selected_year) {
            return Err(ApiError::invalid("year must be between 1970 and 2100"));
        }

        let mut available_years: Vec<i32> = Vec::new();
        {
            let mut stmt = db
                .prepare(
                    "SELECT DISTINCT CAST(strftime('%Y', id / 1000, 'unixepoch', 'localtime') AS INTEGER) AS y
                     FROM revlog
                     ORDER BY y DESC",
                )
                .map_err(db_err)?;
            let rows = stmt.query_map([], |r| r.get::<_, i32>(0)).map_err(db_err)?;
            for row in rows {
                available_years.push(row.map_err(db_err)?);
            }
        }
        if !available_years.contains(&current_year) {
            available_years.push(current_year);
            available_years.sort_unstable_by(|a, b| b.cmp(a));
        }

        // 1. Card maturity distribution
        let (mut new_cnt, mut learning_cnt, mut young_cnt, mut mature_cnt, mut suspended_cnt) =
            (0_i64, 0_i64, 0_i64, 0_i64, 0_i64);
        {
            let mut stmt = db
                .prepare(
                    "SELECT type, queue, ivl, COUNT(*) FROM cards GROUP BY type, queue, ivl >= 21",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                })
                .map_err(db_err)?;
            for row in rows {
                let (card_type, queue, ivl, count) = row.map_err(db_err)?;
                if queue == -1 {
                    suspended_cnt += count;
                } else {
                    match card_type {
                        0 => new_cnt += count,
                        1 | 3 => learning_cnt += count,
                        2 if ivl >= 21 => mature_cnt += count,
                        2 => young_cnt += count,
                        _ => new_cnt += count,
                    }
                }
            }
        }

        // 2. Calendar-year review heatmap
        let mut heatmap = Vec::new();
        let mut total_reviews_year = 0_i64;
        {
            let year_str = format!("{selected_year:04}");
            let mut stmt = db
                .prepare(
                    "SELECT date(id / 1000, 'unixepoch', 'localtime') AS day, COUNT(*)
                     FROM revlog
                     WHERE strftime('%Y', id / 1000, 'unixepoch', 'localtime') = ?1
                     GROUP BY day
                     ORDER BY day ASC",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([year_str], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })
                .map_err(db_err)?;
            for row in rows {
                let (day, count) = row.map_err(db_err)?;
                total_reviews_year += count;
                heatmap.push(json!({ "date": day, "count": count }));
            }
        }

        // 3. 30-day accuracy + current streak
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let since_365d_ms = now_ms - 366 * 86_400 * 1000;
        let since_30d_ms = now_ms - 30 * 86_400 * 1000;

        let mut active_days = std::collections::HashSet::new();
        {
            let mut stmt = db
                .prepare(
                    "SELECT DISTINCT date(id / 1000, 'unixepoch', 'localtime')
                     FROM revlog
                     WHERE id >= ?1",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([since_365d_ms], |r| r.get::<_, String>(0))
                .map_err(db_err)?;
            for row in rows {
                active_days.insert(row.map_err(db_err)?);
            }
        }

        let (reviews_30d, passed_30d): (i64, i64) = db
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(CASE WHEN ease > 1 THEN 1 ELSE 0 END), 0)
                 FROM revlog
                 WHERE id >= ?1",
                [since_30d_ms],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(db_err)?;
        let accuracy_30d = if reviews_30d > 0 {
            ((passed_30d as f64 / reviews_30d as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };

        // Current streak (allowing today to not be reviewed yet if yesterday was
        // reviewed)
        let mut streak_days = 0_i64;
        let today_str: String = db
            .query_row("SELECT date('now', 'localtime')", [], |r| r.get(0))
            .map_err(db_err)?;
        let start_offset = if active_days.contains(&today_str) {
            0
        } else {
            1
        };
        for offset in start_offset..366 {
            let day: String = db
                .query_row(
                    "SELECT date('now', 'localtime', ?1)",
                    [format!("-{offset} days")],
                    |r| r.get(0),
                )
                .map_err(db_err)?;
            if active_days.contains(&day) {
                streak_days += 1;
            } else {
                break;
            }
        }

        // 3. Top leeches (lapses >= 2)
        let mut leeches = Vec::new();
        {
            let mut stmt = db
                .prepare(
                    "SELECT n.id, trim(n.sfld), MAX(c.lapses) AS max_lapses, MAX(c.reps), MAX(c.ivl)
                     FROM notes n
                     JOIN cards c ON c.nid = n.id
                     WHERE c.lapses >= 2
                     GROUP BY n.id
                     ORDER BY max_lapses DESC, MAX(c.reps) DESC
                     LIMIT 10",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(json!({
                        "note_id": r.get::<_, i64>(0)?,
                        "word": r.get::<_, String>(1)?,
                        "lapses": r.get::<_, i64>(2)?,
                        "reps": r.get::<_, i64>(3)?,
                        "interval_days": r.get::<_, i64>(4)?.max(0),
                    }))
                })
                .map_err(db_err)?;
            for row in rows {
                leeches.push(row.map_err(db_err)?);
            }
        }

        Ok(json!({
            "year": selected_year,
            "available_years": available_years,
            "maturity": {
                "new": new_cnt,
                "learning": learning_cnt,
                "young": young_cnt,
                "mature": mature_cnt,
                "suspended": suspended_cnt,
            },
            "reviews_30d": reviews_30d,
            "accuracy_30d": accuracy_30d,
            "total_reviews_year": total_reviews_year,
            "streak_days": streak_days,
            "heatmap": heatmap,
            "leeches": leeches,
        }))
    }
}

fn db_err(err: impl std::fmt::Display) -> ApiError {
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "anki_error",
        err.to_string(),
    )
}

fn extract_definition_text(field_names: &[String], fields: &[String]) -> Option<String> {
    let raw = field_names
        .iter()
        .zip(fields)
        .find(|(name, _)| name.eq_ignore_ascii_case("definition"))
        .map(|(_, v)| v.as_str())?;

    let owned = if let Ok(v) = serde_json::from_str::<Value>(raw) {
        v.get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    } else {
        raw.to_owned()
    };
    let normalized = owned.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

pub fn validate_media_filename(name: &str) -> Result<(), ApiError> {
    if name.trim().is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
        return Err(ApiError::invalid("filename must be a nonempty basename"));
    }
    Ok(())
}
