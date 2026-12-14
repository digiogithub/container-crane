# Smoke suite for the reference product's Terraform provider, run with OpenTofu against
# a local container-crane (scripts/tofu-smoke.sh). Core resources need no Docker; the
# `docker` variable adds a local Docker environment and resources on it.

terraform {
  required_providers {
    portainer = { source = "portainer/portainer", version = "~> 3.1" }
  }
}

variable "endpoint" { type = string }
variable "api_key" {
  type      = string
  sensitive = true
}
variable "docker" {
  type    = bool
  default = false
}

provider "portainer" {
  endpoint = var.endpoint
  api_key  = var.api_key
}

resource "portainer_tag" "prod" {
  name = "smoke-prod"
}

resource "portainer_endpoint_group" "edge" {
  name        = "smoke-group"
  description = "Created by the OpenTofu smoke suite"
  tag_ids     = [portainer_tag.prod.id]
}

resource "portainer_team" "ops" {
  name = "smoke-ops"
}

resource "portainer_user" "dev" {
  username = "smoke-dev"
  password = "smoke-password-123"
  role     = 2
}

resource "portainer_team_membership" "dev_ops" {
  team_id = portainer_team.ops.id
  user_id = portainer_user.dev.id
  role    = 2
}

resource "portainer_registry" "internal" {
  name           = "smoke-registry"
  type           = 3
  url            = "registry.smoke.invalid:5000"
  authentication = true
  username       = "robot"
  password       = "robot-password"
}

resource "portainer_custom_template" "web" {
  title        = "smoke-web"
  description  = "nginx behind a published port"
  note         = "smoke"
  platform     = 1
  type         = 2
  file_content = "services:\n  web:\n    image: nginx:alpine\n"
}

resource "portainer_gitops_source" "repo" {
  name     = "smoke-source"
  url      = "https://git.smoke.invalid/org/app.git"
  interval = "5m"
}

data "portainer_tag" "prod" {
  name       = portainer_tag.prod.name
  depends_on = [portainer_tag.prod]
}

data "portainer_motd" "current" {}

resource "portainer_environment" "local" {
  count               = var.docker ? 1 : 0
  name                = "smoke-docker"
  type                = 1
  environment_address = "unix:///var/run/docker.sock"
  group_id            = portainer_endpoint_group.edge.id
  tag_ids             = [portainer_tag.prod.id]
}

resource "portainer_docker_volume" "data" {
  count       = var.docker ? 1 : 0
  endpoint_id = portainer_environment.local[0].id
  name        = "crane-smoke-data"
  labels      = { "crane.test" = "1" }
}

resource "portainer_docker_network" "back" {
  count       = var.docker ? 1 : 0
  endpoint_id = portainer_environment.local[0].id
  name        = "crane-smoke-back"
  driver      = "bridge"
  labels      = { "crane.test" = "1" }
}

resource "portainer_stack" "app" {
  count               = var.docker ? 1 : 0
  name                = "crane-smoke-app"
  deployment_type     = "standalone"
  method              = "string"
  endpoint_id         = portainer_environment.local[0].id
  stack_file_content  = "services:\n  app:\n    image: alpine:latest\n    command: sleep 600\n    labels:\n      crane.test: \"1\"\n"
}

output "tag_id" { value = data.portainer_tag.prod.id }
