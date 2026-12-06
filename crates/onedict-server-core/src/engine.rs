use std::collections::BTreeMap;

use anki::collection::Collection;
use anki::decks::{Deck, DeckId, NativeDeckName};
use anki::error::OrNotFound;
use anki::notes::{Note as AnkiNote, NoteId};
pub use anki::notetype::NotetypeSchema11;
use anki::notetype::{Notetype, NotetypeId};
use anki::services::CardsService;
use anki_proto::{cards, notes};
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
                .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "anki_error", err.to_string()))?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
                .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "anki_error", err.to_string()))?;
            for row in rows {
                let (did, count) = row.map_err(|err| {
                    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "anki_error", err.to_string())
                })?;
                counts.insert(did, count);
            }
        }
        let total_notes: i64 = self
            .collection
            .storage
            .db()
            .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
            .map_err(|err| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "anki_error", err.to_string()))?;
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
}

pub fn validate_media_filename(name: &str) -> Result<(), ApiError> {
    if name.trim().is_empty() || name.contains(['/', '\\']) || name == "." || name == ".." {
        return Err(ApiError::invalid("filename must be a nonempty basename"));
    }
    Ok(())
}
