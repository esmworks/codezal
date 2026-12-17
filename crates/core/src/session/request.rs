//! The request a turn sends the model: its system prompt, the tools it declares and the history fitted to what the
//! provider takes. A summary that reads the conversation from the provider's cache sends this same request with its
//! instruction added ([`super::compaction`]), so the two are built in one place and cannot drift apart.

use std::sync::Arc;

use codezal_providers::{ModelRequest, Provider};

use crate::config::MODE_PLAN;
use crate::{Client, Engine};

use super::{offered, Session};

impl Session {
    pub(super) async fn turn_request(
        &self,
        eng: &Arc<Engine>,
        client: &Arc<dyn Client>,
        provider: &Arc<dyn Provider>,
        provider_id: Option<&str>,
        model: &str,
    ) -> ModelRequest {
        let model_override = self.state.lock().await.model.clone();
        let registry = self.registry();
        // Read on its own: the history below is read under the same lock, held to the end of the statement.
        let effort = self
            .state
            .lock()
            .await
            .thinking
            .clone()
            .or_else(|| eng.config.thinking.clone());
        let planning = self.state.lock().await.mode == MODE_PLAN;
        let mut items = self.state.lock().await.items.clone();
        // A tool called in the history is declared, though its call may come from before it was held back.
        self.note_called(&items);
        let tools = self.declared_tools(
            eng,
            offered(
                &registry,
                provider.as_ref(),
                eng.config.web_search,
                eng.search_engine().as_ref(),
                eng.advisor_model().is_some(),
            ),
            eng.context_window(model_override.as_deref()),
        );
        codezal_providers::documents::fit_documents(
            &mut items,
            crate::pictures::pdf_input(eng, provider_id, model, provider.as_ref()),
        );
        codezal_providers::images::fit_images(
            &mut items,
            crate::pictures::max_images(provider_id, model),
        );
        ModelRequest {
            model: model.into(),
            system: self.system_prompt(eng, planning, client.wakes(), client.shows_pictures()),
            items,
            tools,
            max_tokens: eng.config.max_output_tokens,
            cache_key: Some(self.id.clone()),
            effort,
            cache_hour: self.cache_hour(),
        }
    }
}
