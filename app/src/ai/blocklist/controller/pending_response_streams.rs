use std::collections::HashMap;

use warpui::{AppContext, ModelContext, ModelHandle, SingletonEntity};

use super::BlocklistAIController;
use super::response_stream::{ResponseStream, ResponseStreamId};
use crate::BlocklistAIHistoryModel;
use crate::ai::agent::CancellationReason;
use crate::ai::agent::conversation::AIConversationId;
#[cfg(all(not(target_family = "wasm"), feature = "local_fs"))]
use crate::ai::backend::local_acp::LocalAcpResponseStream;

#[derive(Clone)]
enum PendingResponseStream {
    Hosted(ModelHandle<ResponseStream>),
    #[cfg(all(not(target_family = "wasm"), feature = "local_fs"))]
    Local(ModelHandle<LocalAcpResponseStream>),
}

impl PendingResponseStream {
    fn cancel(
        self,
        reason: CancellationReason,
        conversation_id: AIConversationId,
        ctx: &mut ModelContext<BlocklistAIController>,
    ) {
        match self {
            Self::Hosted(stream) => stream.update(ctx, |stream, ctx| {
                stream.cancel(reason, conversation_id, ctx)
            }),
            #[cfg(all(not(target_family = "wasm"), feature = "local_fs"))]
            Self::Local(stream) => stream.update(ctx, |stream, ctx| {
                stream.cancel(reason, conversation_id, ctx)
            }),
        }
    }
}

pub(super) struct PendingResponseStreams {
    streams: HashMap<ResponseStreamId, PendingResponseStream>,
}

impl PendingResponseStreams {
    pub fn new() -> Self {
        Self {
            streams: HashMap::new(),
        }
    }

    pub fn has_active_stream_for_conversation(
        &self,
        conversation_id: AIConversationId,
        app: &AppContext,
    ) -> bool {
        let history_model = BlocklistAIHistoryModel::as_ref(app);
        let Some(conversation) = history_model.conversation(&conversation_id) else {
            return false;
        };
        self.streams
            .keys()
            .any(|stream_id| conversation.is_processing_response_stream(stream_id))
    }

    /// Returns the IDs of all in-flight streams owned by the given conversation.
    pub fn stream_ids_for_conversation(
        &self,
        conversation_id: AIConversationId,
        app: &AppContext,
    ) -> Vec<ResponseStreamId> {
        let history_model = BlocklistAIHistoryModel::as_ref(app);
        let Some(conversation) = history_model.conversation(&conversation_id) else {
            return Vec::new();
        };
        self.streams
            .keys()
            .filter(|stream_id| conversation.is_processing_response_stream(stream_id))
            .cloned()
            .collect()
    }

    pub fn register_new_stream(
        &mut self,
        stream_id: ResponseStreamId,
        conversation_id: AIConversationId,
        stream: ModelHandle<ResponseStream>,
        reason: CancellationReason,
        ctx: &mut ModelContext<BlocklistAIController>,
    ) {
        self.try_cancel_streams_for_conversation(conversation_id, reason, ctx);
        self.streams
            .insert(stream_id, PendingResponseStream::Hosted(stream));
    }

    #[cfg(all(not(target_family = "wasm"), feature = "local_fs"))]
    pub fn register_new_local_stream(
        &mut self,
        stream_id: ResponseStreamId,
        conversation_id: AIConversationId,
        stream: ModelHandle<LocalAcpResponseStream>,
        reason: CancellationReason,
        ctx: &mut ModelContext<BlocklistAIController>,
    ) {
        self.try_cancel_streams_for_conversation(conversation_id, reason, ctx);
        self.streams
            .insert(stream_id, PendingResponseStream::Local(stream));
    }

    pub fn cleanup_stream(&mut self, stream_id: &ResponseStreamId) {
        self.streams.remove(stream_id);
    }

    pub fn try_cancel_stream(
        &mut self,
        stream_id: &ResponseStreamId,
        reason: CancellationReason,
        ctx: &mut ModelContext<BlocklistAIController>,
    ) -> bool {
        // Look up which conversation owns this stream before cancellation can
        // finalize and remove its exchange tracking.
        let Some(conversation_id) =
            BlocklistAIHistoryModel::as_ref(ctx).conversation_for_response_stream(stream_id)
        else {
            log::warn!("Could not find conversation for stream {stream_id:?}, cannot cancel");
            return false;
        };

        let Some(stream) = self.streams.get(stream_id).cloned() else {
            return false;
        };
        match &stream {
            PendingResponseStream::Hosted(_) => {
                // Hosted cancellation emits its terminal event synchronously and
                // expects the pending entry to have already been removed.
                self.streams.remove(stream_id);
            }
            #[cfg(all(not(target_family = "wasm"), feature = "local_fs"))]
            PendingResponseStream::Local(_) => {
                // Keep local cancellation registered until the ACP actor confirms
                // that its process has terminated and been reaped.
            }
        }
        stream.cancel(reason, conversation_id, ctx);
        true
    }

    /// Cancels all streams for the given conversation
    pub fn try_cancel_streams_for_conversation(
        &mut self,
        conversation_id: AIConversationId,
        reason: CancellationReason,
        ctx: &mut ModelContext<BlocklistAIController>,
    ) -> bool {
        let stream_ids = self.stream_ids_for_conversation(conversation_id, ctx);
        if stream_ids.is_empty() {
            return false;
        }

        for stream_id in stream_ids {
            log::info!(
                "Canceling active stream for conversation_id={conversation_id:?}, \
                 reason={reason}, backtrace=\n{}",
                std::backtrace::Backtrace::force_capture()
            );
            self.try_cancel_stream(&stream_id, reason, ctx);
        }
        true
    }
}
