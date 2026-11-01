mod answers;
mod catalogue;
mod limits;
mod service;

use super::*;

use serde_json::json;
use wizc::compiler_control::CompilerProfile;

pub(super) fn open(service: &mut Service, file: &Path) {
    service
        .call("open", &json!({ "file": file.to_string_lossy() }))
        .expect("program opens");
}

impl Service {
    pub(crate) fn session_of(&self, file: &str) -> Option<&Session> {
        self.find(file).map(|index| &self.programs[index].session)
    }

    pub(crate) fn open_buffer(&mut self, file: &str, source: String) -> Result<(), QueryError> {
        let request = CompilerRequest::new(wizc::compiler_control::CompilerProfile::default());
        let opened = self.open_buffer_with_request(&request, file, source);
        publish_prepared_query(&request, opened)
    }

    pub(crate) fn open_buffer_with_request(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: String,
    ) -> Result<(), QueryError> {
        self.open_buffer_prepared_with_request(request, file, source, || Ok(()))
    }

    pub(crate) fn open_buffer_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: String,
        prepare: impl FnOnce() -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.open_buffer_view_prepared_with_request(request, file, &source, |_| prepare())
    }

    pub(crate) fn close(&mut self, file: &str) -> Result<(), QueryError> {
        let request = CompilerRequest::new(wizc::compiler_control::CompilerProfile::default());
        let closed = self.close_with_request(&request, file);
        publish_prepared_query(&request, closed)
    }

    pub(crate) fn close_with_request(
        &mut self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<(), QueryError> {
        self.close_prepared_with_request(request, file, || Ok(()))
    }

    pub(crate) fn close_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        prepare: impl FnOnce() -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.close_view_prepared_with_request(request, file, |_| prepare())
    }

    pub(crate) fn call(&mut self, method: &str, params: &Value) -> Result<Value, QueryError> {
        self.call_with_transport(method, params, &[])
    }

    /// Permits names owned by a frontend wrapper without copying its payload.
    pub(crate) fn call_with_transport(
        &mut self,
        method: &str,
        params: &Value,
        transport_params: &[&str],
    ) -> Result<Value, QueryError> {
        let request = CompilerRequest::new(wizc::compiler_control::CompilerProfile::default());
        let answer = if transport_params.is_empty() {
            self.call_with_request(&request, method, params)
        } else {
            self.call_prepared_with_request(&request, method, params, transport_params, |answer| {
                Ok(answer.to_value())
            })
        };
        publish_prepared_query(&request, answer)
    }

    pub(crate) fn call_with_request(
        &mut self,
        request: &CompilerRequest,
        method: &str,
        params: &Value,
    ) -> Result<Value, QueryError> {
        self.call_prepared_with_request(
            request,
            method,
            params,
            &[],
            |answer| Ok(answer.to_value()),
        )
    }

    pub(crate) fn read_with_request(
        &self,
        request: &CompilerRequest,
        method: &str,
        params: &Value,
        transport_params: &[&str],
    ) -> Result<Value, QueryError> {
        request.poll()?;
        let kind = validate_query(request, method, params, transport_params)?;
        let answer = self.read_query(request, kind, params)?;
        prepare_query_answer(request, answer, |answer| Ok(answer.to_value()))
    }

    pub(crate) fn find(&self, file: &str) -> Option<usize> {
        self.view().find(file)
    }

    #[must_use]
    fn with_limits(limits: ServiceLimits) -> Self {
        Self {
            limits,
            ..Self::new()
        }
    }
}
