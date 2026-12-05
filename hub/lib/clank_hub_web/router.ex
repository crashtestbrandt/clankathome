defmodule ClankHubWeb.Router do
  use ClankHubWeb, :router

  # ClankHubWeb.Plugs.HostCheck has already run in the endpoint.
  pipeline :browser do
    plug :accepts, ["html"]
    plug :fetch_session
    plug :fetch_live_flash
    plug :put_root_layout, html: {ClankHubWeb.Layouts, :root}
    plug :protect_from_forgery
    plug ClankHubWeb.Plugs.SecurityHeaders
    plug ClankHubWeb.Plugs.SessionGate
  end

  scope "/", ClankHubWeb do
    pipe_through :browser

    live_session :local, on_mount: [{ClankHubWeb.LiveGate, :default}] do
      live "/", DashboardLive
      live "/outbox", OutboxLive.Index
      live "/outbox/:id", OutboxLive.Show
      live "/schedule", ScheduleLive
      live "/projects", ProjectsLive
    end
  end
end
