// Hand-written until the server publishes its OpenAPI document; then these are
// generated with openapi-typescript (ADR 0003).

/** `GET /api/status` (compatible API, PascalCase). */
export interface Status {
	Version: string;
	InstanceID: string;
}

/** `GET /api/crane/system/info` (native API). */
export interface SystemInfo {
	name: string;
	version: string;
	compat_version: string;
	instance_id: string;
	uptime_secs: number;
}
