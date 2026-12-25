use crate::helper;
use crate::helper::ResultExtension;
use crate::logger::Tunnel;
use crate::objects::*;
use crate::openapi_helper;
use crate::serializer_helper;
use map_tuple::TupleMap0;
use map_tuple::TupleMap1;
use regex::Regex;
use serde_json::from_str;
use std::collections::HashMap;
use std::collections::HashSet;
use std::convert::identity;
use std::ffi::os_str::Display;
use std::fs;
use std::marker::PhantomData;
use std::ops::Deref;
use std::path;
use std::path::Path;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::SystemTime;
use thiserror::Error;

use chrono::DateTime;
use chrono::NaiveDateTime;
use chrono::Utc;
use derive_new::new;
use either::Either;
use itertools::Itertools;
use jq::JsonFilter;
use reqwest;

#[derive(new)]
pub struct Runtime {
    pub apps: Vec<App>,
    pub hook: Hook,
    pub client: reqwest::blocking::Client,
    pub tunnel: Box<dyn Tunnel>,
}

#[derive(Clone, Copy, Debug)]
pub struct AppLink(pub usize);
#[derive(Clone, Copy, Debug)]
pub struct EnvironmentLink(pub usize, pub usize);
#[derive(Clone, Copy)]
pub struct EndpointLink(pub usize, pub usize);
#[derive(Error, Debug, Clone)]
pub enum SendError {
    #[error("Url building failure: {0}")]
    URLBuildError(String),
    #[error("Failed to send HTTP request: {0}")]
    HTTPSendError(String),
    #[error("Authentication method misbheaved: {0}")]
    AuthenticationMethodMisbehaved(String),
}
#[derive(Error, Debug, Clone)]
pub enum GetDefaultError {
    #[error("For {0}: not defined")]
    NoDefaultDefined(String),
    #[error("For {0}: \"{1}\" doesn't exist")]
    DefinedDefaultDoesntExist(String, String),
}

impl AppLink {
    pub fn get(self, runtime: &Runtime) -> &App {
        return &runtime.apps[self.0];
    }
    pub fn get_mut(self, runtime: &mut Runtime) -> &mut App {
        return &mut runtime.apps[self.0];
    }
    pub fn env(self, id: usize) -> EnvironmentLink {
        return EnvironmentLink(self.0, id);
    }
}
impl EnvironmentLink {
    pub fn get(self, runtime: &Runtime) -> &Environment {
        return &runtime.apps[self.0].environments[self.1];
    }
    pub fn get_mut(self, runtime: &mut Runtime) -> &mut Environment {
        return &mut runtime.apps[self.0].environments[self.1];
    }
}
impl EndpointLink {
    pub fn get(self, runtime: &Runtime) -> &Endpoint {
        return &runtime.apps[self.0].endpoints[self.1];
    }
    pub fn get_mut(self, runtime: &mut Runtime) -> &mut Endpoint {
        let endpoint = self.get_mut_dont_pollute(runtime);
        endpoint.pure = false;
        return endpoint;
    }
    pub fn get_mut_dont_pollute(self, runtime: &mut Runtime) -> &mut Endpoint {
        return &mut runtime.apps[self.0].endpoints[self.1];
    }
}

impl Runtime {
    pub fn create_snapshot(&self) -> Snapshot {
        return Snapshot::new(self.apps.clone(), self.hook.clone());
    }
    pub fn into_snapshot(self) -> Snapshot {
        return Snapshot::new(self.apps, self.hook);
    }

    pub fn create_environment(&mut self, app: AppLink, name: String, url: String) {
        app.get_mut(self).environments.push(Environment {
            name: name,
            url: url,
            auth: None,
        });
    }
    pub fn create_app(&mut self, name: String) {
        self.apps.push(App {
            environments: vec![],
            name,
            endpoints: vec![],
        })
    }
    pub fn get_default_env(&self, app: AppLink) -> Result<EnvironmentLink, GetDefaultError> {
        let app_instance = app.get(self);
        let default_context = format!("default env in app {}", app_instance.name);
        if let Some(default_env_name) = self.hook.default_envs.get(&app_instance.name) {
            return Ok(EnvironmentLink(
                app.0,
                app_instance
                    .environments
                    .iter()
                    .position(|env| &env.name == default_env_name)
                    .ok_or(GetDefaultError::DefinedDefaultDoesntExist(
                        default_context,
                        default_env_name.to_string(),
                    ))?,
            ));
        }
        return Err(GetDefaultError::NoDefaultDefined(default_context));
    }
    pub fn get_default_app(&self) -> Result<AppLink, GetDefaultError> {
        let default_context = format!("default app");
        if let Some(default_app) = &self.hook.default_app {
            return Ok(AppLink(
                self.apps
                    .iter()
                    .position(|app| &app.name == default_app)
                    .ok_or(GetDefaultError::DefinedDefaultDoesntExist(
                        default_context,
                        default_app.to_string(),
                    ))?,
            ));
        }
        return Err(GetDefaultError::NoDefaultDefined(default_context));
    }
    fn build_url(
        &self,
        endpoint: &Endpoint,
        env: &Environment,
        path_params: &Vec<String>,
    ) -> Result<String, String> {
        let pparamas = helper::get_pparams(&endpoint.url);
        if pparamas.len() != path_params.len() {
            return Err("Invalid amounts of pparams".to_string());
        }
        let mut full = endpoint.url.clone();
        for (schemapparam, pparam) in pparamas.iter().zip(path_params.iter()) {
            full = full.replace(format!("<{}>", schemapparam).as_str(), pparam);
        }
        let result = Ok(format!("{}/{}", env.url, full));
        return result;
    }
    pub fn create_endpoint(
        &mut self,
        app: AppLink,
        url: String,
        name: String,
        kind: HTTPMethod,
        schema: Option<EndpointSchema>,
        pure: bool,
    ) -> EndpointLink {
        let top_index = app.get(self).endpoints.len();
        app.get_mut(self).endpoints.push(Endpoint {
            url: url.replace("{", "<").replace("}", ">"),
            kind: kind,
            name,
            schema: schema,
            pure: pure,
        });
        return EndpointLink(app.0, top_index);
    }
    pub fn get_endpoints(&self, app: AppLink) -> &Vec<Endpoint> {
        return &app.get(self).endpoints;
    }
    pub fn get_endpoint<'a>(&'a self, app: AppLink, name: &str) -> Option<EndpointLink> {
        let index = app
            .get(self)
            .endpoints
            .iter()
            .enumerate()
            .filter(|(_, t)| t.name == name)
            .next()?
            .0;
        return Some(EndpointLink(app.0, index));
    }
    pub fn find_env(
        &mut self,
        app: AppLink,
        name: Option<&str>,
    ) -> Result<EnvironmentLink, String> {
        if name.is_none() {
            return self.get_default_env(app).stringify_er();
        }
        let name = name.unwrap();
        if name.eq_ignore_ascii_case("default") {
            return self.get_default_env(app).stringify_er();
        }
        let maybe_id = app
            .get(self)
            .environments
            .iter()
            .position(|e| e.name == name)
            .ok_or(format!("No environment with name {name}"));

        return maybe_id.map(|val| app.env(val));
    }
    pub fn find_app(&self, name: Option<&str>) -> Result<AppLink, String> {
        if name.is_none() {
            return self.get_default_app().stringify_er();
        }
        let name = name.unwrap();
        if name.eq_ignore_ascii_case("default") {
            return self.get_default_app().stringify_er();
        }

        let maybe_id = self
            .apps
            .iter()
            .position(|e| e.name == name)
            .ok_or(format!("App {name} doesn't exists"));

        return maybe_id.map(|val| AppLink(val));
    }
    fn sure_auth_needs_refresh(&self, env: EnvironmentLink) -> bool {
        return matches!(
            env.get(self).auth,
            Some(AuthMethod::AutoBearerToken(_, None))
        );
    }
    fn can_refresh_help_after_401_or_403(&self, env: EnvironmentLink) -> bool {
        return matches!(env.get(self).auth, Some(AuthMethod::AutoBearerToken(_, _)));
    }
    fn refresh_auth(&mut self, env: EnvironmentLink) -> Result<(), String> {
        self.tunnel.log("Refreshing auth");
        let host = env.get(self).url.clone();
        let auth = env.get(self).auth.as_ref();
        if auth.is_none() {
            return Ok(());
        }
        let auth = auth.unwrap();
        match auth {
            AuthMethod::SetBearerToken(_) => {}
            AuthMethod::AutoBearerToken(auto_token_method, _auto_token_cached) => {
                let response = self
                    .client
                    .request(
                        auto_token_method.method.into(),
                        format!("{}/{}", host, auto_token_method.endpoint),
                    )
                    .header("Content-Type", "application/json")
                    .body(serde_json::to_string(&auto_token_method.payload).unwrap())
                    .send()
                    .str_er_with_context("Failed to refresh token")?;
                let status = response.status();
                if status != 200 {
                    return Err(format!(
                        "Token endpoint returned result different than 200, it returned {status}"
                    ));
                }
                let text = response.text().unwrap_or("".to_string());
                let json_value: Json = serde_json::from_str(&text)
                    .str_er_with_context("Non json response from token endpoint")?;
                let filter =
                    JsonFilter::from_str(&auto_token_method.output_jq).expect("Type assumption");
                let value = filter
                    .filter_json(json_value)
                    .str_er_with_context("Couldn't apply jq to result")?;
                let str_value: &str = value
                    .as_str()
                    .ok_or("Token endpoint returned non string as token")?;
                env.get_mut(self).auth = Some(AuthMethod::AutoBearerToken(
                    auto_token_method.clone(),
                    Some(str_value.to_string()),
                ));
            }
            AuthMethod::SimpleAuth { username, password } => {}
        }
        Ok(())
    }

    pub fn send(
        &mut self,
        env: EnvironmentLink,
        endpoint: EndpointLink,
        params: &HashMap<String, String>,
        pparams: &Vec<String>,
        payload: Option<&str>,
    ) -> Result<reqwest::blocking::Response, SendError> {
        let mut did_refresh = false;
        if self.sure_auth_needs_refresh(env) {
            self.tunnel.log("Auth in incomplete state, will refresh");
            self.refresh_auth(env)
                .map_err(SendError::AuthenticationMethodMisbehaved)?;
            did_refresh = true
        }
        let result = self._send(env, endpoint, params, pparams, payload);
        if !did_refresh && self.can_refresh_help_after_401_or_403(env) {
            if let Ok(result) = &result {
                let status = result.status();
                if status == 401 || status == 403 {
                    self.tunnel.log(&format!(
                        "Received {status} but token may be stale, will refresh"
                    ));
                    self.refresh_auth(env)
                        .map_err(SendError::AuthenticationMethodMisbehaved)?;
                    self.tunnel.log("Sending again, after refreshing auth");
                    return self._send(env, endpoint, params, pparams, payload);
                }
            }
        }
        return result;
    }

    fn _send(
        &mut self,
        env: EnvironmentLink,
        endpoint: EndpointLink,
        params: &HashMap<String, String>,
        pparams: &Vec<String>,
        payload: Option<&str>,
    ) -> Result<reqwest::blocking::Response, SendError> {
        let env = env.get(self);
        let endpoint = endpoint.get(self);
        let kind = endpoint.kind;

        let url = self
            .build_url(endpoint, env, pparams)
            .map_err(SendError::URLBuildError)?;
        let payload_str = payload.unwrap_or("").to_string();
        self.tunnel
            .log(&format!("sending \"{payload_str}\" to {url}"));
        let mut builder = self
            .client
            .request(kind.into(), url)
            .query(params)
            .body(payload_str)
            .header("Content-Type", "application/json");
        if let Some(auth) = &env.auth {
            builder = match &auth {
                AuthMethod::SetBearerToken(token) => builder.bearer_auth(token),
                AuthMethod::SimpleAuth { username, password } => {
                    builder.basic_auth(username, password.clone())
                }
                AuthMethod::AutoBearerToken(_, Some(auth_cache)) => builder.bearer_auth(auth_cache),
                AuthMethod::AutoBearerToken(_, None) => {
                    panic!("Not refreshed auto token");
                }
            }
        }
        return builder
            .send()
            .stringify_er()
            .map_err(SendError::HTTPSendError);
    }

    pub fn set_auth(&mut self, env: EnvironmentLink, auth: AuthMethod) {
        env.get_mut(self).auth = Some(auth);
    }

    pub fn _equate_path(t: &str) -> String {
        let regex = Regex::new(r"\{.*?\}").unwrap();
        return regex.replace_all(t, "").to_string();
    }
    pub fn load_schema(&mut self, app: AppLink, spec: openapiv3::OpenAPI) -> Result<(), String> {
        let endpoints_len_at_start = app.get(self).endpoints.len();
        let app_instance = app.get(self);
        let existing_patches: HashMap<(String, HTTPMethod), EndpointLink> = app_instance
            .endpoints
            .iter()
            .map(|t| (t.url.replace("<", "{").replace(">", "}"), t.kind))
            .map(|(t, m)| (Runtime::_equate_path(&t), m))
            .enumerate()
            .map(|(i, (t, m))| ((t, m), EndpointLink(app.0, i)))
            .collect(); // fix me: regardles of how they are saved there should be type to save them agnosticily

        for (path, operations) in spec.paths.iter() {
            let maybe_operations = operations.clone().into_item();
            if maybe_operations.is_none() {
                self.tunnel
                    .warning(&format!("Unresolverable ref found at {path}"));
                continue;
            }
            let operations = maybe_operations.unwrap();
            let mut path = path.to_string();
            // according to open api specs, they should always start with slash, check for sanity anywa
            if path.starts_with(r"/") {
                self.tunnel.log("skip slash");
                path = path[1..].to_string();
            }
            let equated_path = Runtime::_equate_path(&path);
            self.tunnel.log(&format!("Browsing path: {path}"));
            for (op, method) in vec![
                (operations.get, HTTPMethod::GET),
                (operations.post, HTTPMethod::POST),
                (operations.put, HTTPMethod::PUT),
                (operations.delete, HTTPMethod::DELETE),
                (operations.patch, HTTPMethod::PATCH),
            ]
            .into_iter()
            .filter_map(|(op, method)| op.map(|o| (o, method)))
            {
                self.tunnel.log(&format!(
                    "Got method: {:?} with operation_id: {:?}",
                    method, op.operation_id
                ));

                let name = op
                    .operation_id
                    .clone()
                    .or(op.summary.clone())
                    .map(|t| t.replace(" ", "_"));
                if name.is_none() {
                    self.tunnel.log("Will skip, can't decide on name");
                    continue;
                }
                let name = name.unwrap();
                let existing = existing_patches
                    .get(&(equated_path.clone(), method))
                    .map(|t| *t);
                let endpoint = existing.unwrap_or_else(|| {
                    self.create_endpoint(
                        app,
                        path.clone(), // fixme: this clone can probably be removed
                        name.replace(".", "").to_lowercase(),
                        method,
                        None,
                        true,
                    )
                });
                endpoint.get_mut_dont_pollute(self).schema = Some(
                    openapi_helper::build_endpoint_schema_from_openapi_schema(&spec, &op),
                )
            }
        }
        self.tunnel.log(&format!(
            "Added {} new endpoints",
            app.get(self).endpoints.len() - endpoints_len_at_start,
        ));
        return Ok(());
    }
}
