//! Payloads of the compatible Kubernetes helper API (`/api/kubernetes/{id}/...`).
//!
//! The reference mixes casings: configuration, network and namespace objects use
//! PascalCase, dashboard, events, RBAC and volume objects use camelCase. Kubernetes
//! objects embedded as-is (namespace status, quotas, role refs) are plain JSON values.
//! Input payloads are parsed case-insensitively (lowercase field names, see
//! [`crate::input`]); maps of user data (`data`, `selector`, `labels`, `annotations`)
//! must keep their keys, so handlers parse them with [`KUBE_OPAQUE_KEYS`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Extra keys kept untouched when parsing Kubernetes helper payloads.
pub const KUBE_OPAQUE_KEYS: &[&str] = &["data", "selector", "matchlabels"];

pub type StringMap = BTreeMap<String, String>;

/// `GET /api/kubernetes/{id}/dashboard`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dashboard {
    pub applications_count: i64,
    pub config_maps_count: i64,
    pub ingresses_count: i64,
    pub namespaces_count: i64,
    pub secrets_count: i64,
    pub services_count: i64,
    pub volumes_count: i64,
}

/// One namespace of `GET /api/kubernetes/{id}/namespaces`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct NamespaceInfo {
    pub id: String,
    pub name: String,
    /// The Kubernetes `NamespaceStatus` (`{"phase": "Active"}`).
    pub status: Value,
    pub annotations: StringMap,
    pub creation_date: String,
    pub namespace_owner: String,
    pub is_system: bool,
    pub is_default: bool,
    /// The namespace's ResourceQuota object, when asked for (`withResourceQuota=true`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_quota: Option<Value>,
    pub unhealthy_event_count: i64,
}

/// Quota part of a namespace create/update.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct ResourceQuotaInput {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub cpu: String,
    #[serde(default)]
    pub memory: String,
}

/// Body of `POST /api/kubernetes/{id}/namespaces` and the namespace updates.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct NamespaceDetails {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub annotations: Option<StringMap>,
    #[serde(default)]
    pub resourcequota: Option<ResourceQuotaInput>,
}

/// Body of `PUT /api/kubernetes/{id}/namespaces/{ns}/system`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct SystemToggle {
    #[serde(default)]
    pub system: bool,
}

/// A workload using a ConfigMap or Secret.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ConfigurationOwner {
    pub id: String,
    pub name: String,
    pub resource_kind: String,
}

/// A ConfigMap or Secret (`SecretType` is set for Secrets only).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Configuration {
    #[serde(rename = "UID")]
    pub uid: String,
    pub name: String,
    pub namespace: String,
    pub annotations: StringMap,
    pub labels: StringMap,
    /// Values as text. Left out of Secrets for users without the secret-read permission.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<StringMap>,
    pub creation_date: String,
    pub configuration_owner: String,
    pub configuration_owner_id: String,
    pub configuration_owners: Vec<ConfigurationOwner>,
    pub is_used: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_type: Option<String>,
}

/// Body of the ConfigMap/Secret create and update calls. A missing map leaves the
/// live value untouched on update.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct ConfigurationWrite {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub data: Option<StringMap>,
    #[serde(default)]
    pub labels: Option<StringMap>,
    #[serde(default)]
    pub annotations: Option<StringMap>,
    #[serde(default)]
    pub secrettype: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ServicePort {
    pub name: String,
    pub node_port: i64,
    pub port: i64,
    pub protocol: String,
    pub target_port: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ServiceIngress {
    pub hostname: String,
    #[serde(rename = "IP")]
    pub ip: String,
}

/// A Service.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ServiceInfo {
    #[serde(rename = "UID")]
    pub uid: String,
    pub name: String,
    pub namespace: String,
    pub annotations: StringMap,
    pub labels: StringMap,
    #[serde(rename = "Type")]
    pub kind: String,
    pub ports: Vec<ServicePort>,
    pub selector: StringMap,
    #[serde(rename = "ClusterIPs")]
    pub cluster_ips: Vec<String>,
    #[serde(rename = "ExternalIPs")]
    pub external_ips: Vec<String>,
    pub external_name: String,
    pub ingress_status: Vec<ServiceIngress>,
    pub allocate_load_balancer_node_ports: bool,
    pub creation_date: String,
    /// Applications selected by the Service (`withApplications=true`).
    pub applications: Vec<Application>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct ServicePortWrite {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub nodeport: i64,
    #[serde(default)]
    pub port: i64,
    #[serde(default)]
    pub protocol: String,
    /// A number or a port name; numbers may come as JSON numbers.
    #[serde(default)]
    pub targetport: Value,
}

/// Body of the Service create/update calls.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct ServiceWrite {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub annotations: StringMap,
    #[serde(default)]
    pub labels: StringMap,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub ports: Vec<ServicePortWrite>,
    #[serde(default)]
    pub selector: StringMap,
    #[serde(default)]
    pub externalips: Vec<String>,
    #[serde(default)]
    pub externalname: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct IngressPath {
    pub ingress_name: String,
    pub host: String,
    pub path: String,
    pub path_type: String,
    pub service_name: String,
    pub port: i64,
    pub port_name: String,
    pub has_service: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct IngressTls {
    pub hosts: Vec<String>,
    pub secret_name: String,
}

/// An Ingress.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct IngressInfo {
    #[serde(rename = "UID")]
    pub uid: String,
    pub name: String,
    pub namespace: String,
    pub class_name: String,
    /// Controller of the ingress class (`k8s.io/ingress-nginx`, `traefik.io/ingress-controller`...).
    #[serde(rename = "Type")]
    pub kind: String,
    pub annotations: StringMap,
    pub labels: StringMap,
    pub hosts: Vec<String>,
    pub paths: Vec<IngressPath>,
    #[serde(rename = "TLS")]
    pub tls: Vec<IngressTls>,
    pub creation_date: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct IngressPathWrite {
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub pathtype: String,
    #[serde(default)]
    pub servicename: String,
    #[serde(default)]
    pub port: i64,
    #[serde(default)]
    pub portname: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct IngressTlsWrite {
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub secretname: String,
}

/// Body of the Ingress create/update calls.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct IngressWrite {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub classname: String,
    #[serde(default)]
    pub annotations: StringMap,
    #[serde(default)]
    pub labels: StringMap,
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub paths: Vec<IngressPathWrite>,
    #[serde(default)]
    pub tls: Vec<IngressTlsWrite>,
}

/// An IngressClass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct IngressClass {
    pub name: String,
    pub controller: String,
    pub is_default: bool,
    pub annotations: StringMap,
}

/// A workload (Deployment, StatefulSet, DaemonSet) with its basic fields.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Application {
    pub id: String,
    pub uid: String,
    pub name: String,
    pub namespace: String,
    pub resource_pool: String,
    pub kind: String,
    pub application_type: String,
    /// `Replicated` or `Global` (DaemonSet).
    pub deployment_type: String,
    pub image: String,
    /// The pod template's containers, as Kubernetes JSON.
    pub containers: Vec<Value>,
    pub creation_date: String,
    pub labels: StringMap,
    pub annotations: StringMap,
    pub match_labels: StringMap,
    pub application_owner: String,
    pub stack_name: String,
    pub status: String,
    pub running_pods_count: i64,
    pub total_pods_count: i64,
    pub service_name: String,
    pub service_type: String,
    pub service_id: String,
    /// The application's pods (own shape).
    pub pods: Vec<ApplicationPod>,
    /// Ports of the Service exposing the application (own shape).
    pub published_ports: Vec<PublishedPort>,
    /// Requests and limits summed over the running pods.
    pub resource: ApplicationResource,
    /// ConfigMaps and Secrets the pod template uses (env, envFrom, volumes).
    pub configurations: Vec<ApplicationConfiguration>,
}

/// A pod of an application (the reference's fields plus `RestartCount`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ApplicationPod {
    pub name: String,
    pub uid: String,
    pub node_name: String,
    /// The pod phase.
    pub status: String,
    #[serde(rename = "PodIP")]
    pub pod_ip: String,
    /// First container of the pod.
    pub container_name: String,
    pub image: String,
    pub image_pull_policy: String,
    /// Requests and limits of the pod's containers.
    pub resource: ApplicationResource,
    pub restart_count: i64,
    pub creation_date: String,
}

/// A port of the Service exposing an application (the reference's `Port` and
/// `IngressRules`, plus the Service port details).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PublishedPort {
    pub port: i64,
    /// A number or a named container port.
    pub target_port: String,
    pub node_port: i64,
    pub protocol: String,
    /// Ingress rules routing to this Service port.
    pub ingress_rules: Vec<IngressRule>,
}

/// An ingress rule routing to a published port.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct IngressRule {
    pub host: String,
    /// Address the ingress controller published for the ingress, if any.
    #[serde(rename = "IP")]
    pub ip: String,
    pub path: String,
    #[serde(rename = "TLS")]
    pub tls: Vec<TlsInfo>,
}

/// TLS entry of an ingress covering a rule's host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TlsInfo {
    pub hosts: Vec<String>,
}

/// A ConfigMap or Secret used by an application.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ApplicationConfiguration {
    /// `ConfigMap` or `Secret`.
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventObject {
    pub kind: String,
    pub name: String,
    pub namespace: String,
    pub uid: String,
}

/// An event.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub uid: String,
    pub name: String,
    pub namespace: String,
    pub kind: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub reason: String,
    pub message: String,
    pub count: i64,
    pub event_time: String,
    pub first_timestamp: String,
    pub last_timestamp: String,
    pub involved_object: EventObject,
}

/// A ClusterRole or Role (`namespace` empty for cluster roles).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RbacRole {
    pub uid: String,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub namespace: String,
    pub creation_date: String,
    pub is_system: bool,
}

/// A ClusterRoleBinding or RoleBinding.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RbacBinding {
    pub uid: String,
    pub name: String,
    pub namespace: String,
    pub role_ref: Value,
    pub subjects: Vec<Value>,
    pub creation_date: String,
    pub is_system: bool,
}

/// A ServiceAccount.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceAccount {
    pub uid: String,
    pub name: String,
    pub namespace: String,
    pub labels: StringMap,
    pub annotations: StringMap,
    pub image_pull_secrets: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automount_service_account_token: Option<bool>,
    pub creation_date: String,
    pub is_system: bool,
}

/// A PersistentVolumeClaim.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistentVolumeClaim {
    pub id: String,
    pub name: String,
    pub namespace: String,
    pub labels: StringMap,
    pub access_modes: Vec<String>,
    /// The access modes spelled out (`ReadWriteOnce`, ...), as the reference lists them.
    pub human_readable_access_modes: Vec<String>,
    pub phase: String,
    pub storage_class: String,
    pub storage_request: String,
    /// Requested size in bytes (0 when not parseable).
    pub storage: i64,
    pub resources_requests: Value,
    pub volume_mode: String,
    pub volume_name: String,
    pub creation_date: String,
    pub allow_volume_expansion: bool,
    pub owning_applications: Vec<Application>,
}

/// A PersistentVolume.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistentVolume {
    pub name: String,
    pub labels: StringMap,
    pub annotations: StringMap,
    pub access_modes: Vec<String>,
    pub human_readable_access_modes: Vec<String>,
    pub capacity: Value,
    /// The CSI source of the volume, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub csi: Option<Value>,
    pub claim_ref: Value,
    pub storage_class_name: String,
    pub persistent_volume_reclaim_policy: String,
    pub volume_mode: String,
    pub status: String,
    pub creation_date: String,
}

/// A StorageClass.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageClass {
    pub name: String,
    pub provisioner: String,
    pub reclaim_policy: String,
    /// `Immediate` or `WaitForFirstConsumer` (ours; not in the reference's type).
    pub volume_binding_mode: String,
    pub allow_volume_expansion: bool,
    pub is_default: bool,
    pub parameters: StringMap,
    pub labels: StringMap,
    pub annotations: StringMap,
    pub mount_options: Vec<String>,
    pub creation_date: String,
}

/// One entry of `GET /api/kubernetes/{id}/volumes`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeInfo {
    pub persistent_volume_claim: PersistentVolumeClaim,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persistent_volume: Option<PersistentVolume>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage_class: Option<StorageClass>,
}

/// Body of `POST /api/kubernetes/{id}/nodes/{name}/drain` (all optional, `kubectl drain`
/// meanings). A missing option keeps the lenient default: DaemonSet pods skipped, pods
/// with emptyDir data and unmanaged pods evicted, eviction API, one attempt.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct DrainPayload {
    #[serde(default)]
    pub ignoredaemonsets: Option<bool>,
    #[serde(default)]
    pub deleteemptydirdata: Option<bool>,
    #[serde(default)]
    pub force: Option<bool>,
    #[serde(default)]
    pub disableeviction: Option<bool>,
    #[serde(default)]
    pub graceperiodseconds: Option<i64>,
    #[serde(default)]
    pub timeoutseconds: Option<i64>,
}

/// One ingress controller (an IngressClass) of `GET /api/kubernetes/{id}/ingresscontrollers`
/// and `/namespaces/{ns}/ingresscontrollers`, with whether it may be used.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct IngressController {
    /// The controller of the class (`spec.controller`).
    pub name: String,
    /// The IngressClass name.
    pub class_name: String,
    /// `nginx`, `traefik`, `other` (detected) or `custom` (added by hand).
    #[serde(rename = "Type")]
    pub kind: String,
    /// Whether ingresses may use the class (environment-wide, or in the namespace).
    pub availability: bool,
    /// True when the class has never been configured.
    pub new: bool,
    /// True when an ingress (in scope) uses the class.
    pub used: bool,
    /// Blocked environment-wide.
    pub blocked: bool,
    /// Namespaces where the class is blocked.
    pub blocked_namespaces: Vec<String>,
}

/// One entry of the ingress controller update bodies (a JSON list of these).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct IngressControllerWrite {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub classname: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub availability: bool,
}

/// `GET /api/kubernetes/{id}/metrics/applications_resources`: sums of the requests and
/// limits of the running pods (CPU in cores, as a number; memory in bytes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ApplicationResource {
    pub cpu_request: f64,
    pub cpu_limit: f64,
    pub memory_request: i64,
    pub memory_limit: i64,
}

/// Body of `PUT .../persistent_volume_claims/{name}/resize`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct PvcResize {
    /// `newsize` is the reference's body (`PUT .../persistent_volume_claims/resize`).
    #[serde(default, alias = "storage", alias = "newsize")]
    pub size: String,
    /// Claim name and namespace, for the reference's route (not in the path).
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub namespace: String,
}

/// Body of `PUT /api/kubernetes/{id}/persistent_volumes/{name}/reclaim_policy`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct ReclaimPolicyWrite {
    #[serde(default, alias = "policy", alias = "persistentvolumereclaimpolicy")]
    pub reclaimpolicy: String,
    /// Volume name, for the reference's route (not in the path).
    #[serde(default)]
    pub name: String,
}

/// Body of `POST /api/kubernetes/{id}/manifests/dry_run`: the reference's `manifests`
/// (each entry may hold several documents), or one `manifest`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct ManifestDryRun {
    #[serde(default)]
    pub manifests: Vec<String>,
    #[serde(default, alias = "stackfilecontent", alias = "content")]
    pub manifest: String,
    #[serde(default)]
    pub namespace: Option<String>,
}

/// Outcome of a dry run for one object of a manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DryRunObject {
    /// Position of the document among the non-empty documents of all manifests.
    pub document_index: usize,
    pub api_version: String,
    pub kind: String,
    pub name: String,
    pub namespace: String,
    /// `pass` or `fail` (the reference's field; `valid` says the same).
    pub status: String,
    /// Why the object was rejected; empty when it passed.
    pub message: String,
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl DryRunObject {
    /// Records the outcome in both the reference's fields and ours.
    pub fn outcome(&mut self, error: Option<String>) {
        self.valid = error.is_none();
        self.status = if self.valid { "pass" } else { "fail" }.to_owned();
        self.message = error.clone().unwrap_or_default();
        self.error = error;
    }
}

/// Response of `POST /api/kubernetes/{id}/manifests/dry_run`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DryRunResult {
    pub valid: bool,
    pub results: Vec<DryRunObject>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::parse_with;

    #[test]
    fn casings() {
        let c = Configuration { uid: "u".into(), secret_type: None, ..Default::default() };
        let v = serde_json::to_value(&c).unwrap();
        assert!(v.get("UID").is_some() && v.get("ConfigurationOwners").is_some());
        assert!(v.get("Data").is_none() && v.get("SecretType").is_none());
        let d = serde_json::to_value(Dashboard::default()).unwrap();
        assert!(d.get("configMapsCount").is_some());
        let s = serde_json::to_value(ServiceInfo::default()).unwrap();
        assert!(s.get("ClusterIPs").is_some() && s.get("Type").is_some());
        let i = serde_json::to_value(IngressInfo::default()).unwrap();
        assert!(i.get("TLS").is_some());
        let e = serde_json::to_value(Event::default()).unwrap();
        assert!(e.get("involvedObject").is_some() && e.get("type").is_some());
    }

    #[test]
    fn write_payloads_keep_data_keys() {
        let w: ConfigurationWrite =
            parse_with(br#"{"Name":"c","Data":{"App.Conf":"x"},"Labels":{"A":"b"}}"#, KUBE_OPAQUE_KEYS).unwrap();
        assert_eq!(w.name, "c");
        assert!(w.data.unwrap().contains_key("App.Conf"));
        let s: ServiceWrite = parse_with(
            br#"{"Name":"s","Type":"ClusterIP","Selector":{"App":"x"},"Ports":[{"Port":80,"TargetPort":"8080"}]}"#,
            KUBE_OPAQUE_KEYS,
        )
        .unwrap();
        assert_eq!((s.kind.as_str(), s.ports[0].port), ("ClusterIP", 80));
        assert!(s.selector.contains_key("App"));
        let n: NamespaceDetails =
            parse_with(br#"{"Name":"n","ResourceQuota":{"enabled":true,"cpu":"1","memory":"1Gi"}}"#, &[]).unwrap();
        assert_eq!(n.resourcequota.unwrap().memory, "1Gi");
    }
}

/// A job as `GET /api/kubernetes/{id}/jobs` lists it (`K8sJob`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Job {
    /// Object UID.
    pub id: String,
    pub name: String,
    pub namespace: String,
    /// The namespace is a system namespace.
    pub is_system: bool,
    /// First container's command and arguments, space separated.
    pub command: String,
    /// First container of the pod template (Kubernetes JSON).
    pub container: Value,
    pub backoff_limit: i32,
    pub completions: i32,
    /// `Running`, `Succeeded`, `Failed` or `Pending`.
    pub status: String,
    /// Message of the `Failed` condition.
    pub failed_reason: String,
    /// RFC 3339; empty until known.
    pub start_time: String,
    pub finish_time: String,
    /// Elapsed time from start to finish (or now while running), as `1h2m3s`.
    pub duration: String,
    /// The job's most recent pod.
    pub pod_name: String,
}

/// A cron job as `GET /api/kubernetes/{id}/cron_jobs` lists it (`K8sCronJob`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CronJob {
    pub id: String,
    pub name: String,
    pub namespace: String,
    pub is_system: bool,
    pub command: String,
    pub schedule: String,
    pub suspend: bool,
    /// IANA time zone of the schedule; empty means the controller's.
    pub timezone: String,
    /// Jobs it created.
    pub jobs: Vec<Job>,
}

/// Extra opaque keys of the deployment write and patch bodies (user maps).
pub const DEPLOYMENT_OPAQUE_KEYS: &[&str] = &["selector", "limits", "requests", "podannotations"];

/// `POST`/`PUT /api/kubernetes/{id}/namespaces/{ns}/deployments[/{name}]` body
/// (`K8sDeploymentWriteRequest`): the fields the deployment forms drive. On update a
/// field left out keeps the live value.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct DeploymentWrite {
    #[serde(default)]
    pub name: String,
    pub labels: Option<StringMap>,
    pub annotations: Option<StringMap>,
    pub replicas: Option<i32>,
    /// Only read on create (immutable afterwards).
    pub selector: Option<StringMap>,
    pub pod: Option<PodWrite>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct PodWrite {
    pub labels: Option<StringMap>,
    pub annotations: Option<StringMap>,
    pub containers: Option<Vec<ContainerWrite>>,
    /// Persistent volume claims mounted by the containers.
    pub volumes: Option<Vec<ClaimVolume>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct ContainerWrite {
    #[serde(default)]
    pub name: String,
    pub image: Option<String>,
    pub imagepullpolicy: Option<String>,
    pub command: Option<Vec<String>>,
    pub args: Option<Vec<String>>,
    pub workingdir: Option<String>,
    /// Keys are kept as sent (`env` is opaque to the case folding).
    pub env: Option<Vec<EnvWrite>>,
    pub envfromsecrets: Option<Vec<String>>,
    pub ports: Option<Vec<PortWrite>>,
    pub resources: Option<ResourcesWrite>,
    pub volumemounts: Option<Vec<MountWrite>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EnvWrite {
    #[serde(alias = "Name")]
    pub name: String,
    #[serde(default, alias = "Value")]
    pub value: Option<String>,
    #[serde(default, rename = "secretRef", alias = "secretref", alias = "SecretRef")]
    pub secret_ref: Option<SecretKeyRef>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SecretKeyRef {
    #[serde(alias = "Name")]
    pub name: String,
    #[serde(alias = "Key")]
    pub key: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct PortWrite {
    #[serde(default)]
    pub name: String,
    pub containerport: i32,
    #[serde(default)]
    pub protocol: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct ResourcesWrite {
    #[serde(default)]
    pub limits: StringMap,
    #[serde(default)]
    pub requests: StringMap,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct MountWrite {
    pub name: String,
    pub mountpath: String,
    #[serde(default)]
    pub subpath: String,
    #[serde(default)]
    pub readonly: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct ClaimVolume {
    pub name: String,
    pub claimname: String,
}

/// `PATCH /api/kubernetes/{id}/namespaces/{ns}/deployments/{name}` body.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct DeploymentPatch {
    #[serde(default)]
    pub annotations: StringMap,
    #[serde(default)]
    pub podannotations: StringMap,
}

/// `POST /api/kubernetes/{id}/namespaces/{ns}/persistent_volume_claims` body.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub struct PvcCreate {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub storage: String,
    #[serde(default)]
    pub accessmodes: Vec<String>,
    #[serde(default)]
    pub storageclass: String,
    #[serde(default)]
    pub volumemode: String,
    #[serde(default)]
    pub labels: StringMap,
    #[serde(default)]
    pub annotations: StringMap,
}
