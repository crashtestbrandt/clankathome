defmodule ClankHubWeb.ProjectsLiveTest do
  use ClankHubWeb.ConnCase, async: false

  import Phoenix.LiveViewTest

  test "shows a loading state, then the projects", %{authed: conn} do
    {:ok, view, html} = live(conn, ~p"/projects")
    assert html =~ "projects-loading"

    html = render_async(view)
    refute html =~ "projects-loading"

    assert has_element?(view, "#projects", "owner/name")
    assert has_element?(view, "#projects", "A tiny greeter")
    assert has_element?(view, "#projects .tag-fix", "fix")
    assert has_element?(view, "#projects", "greet prints Helo")
    assert has_element?(view, "#projects", "claimed by another donor")
    assert has_element?(view, "#projects", "Gets no work: archived.")
  end

  test "an error from the daemon is shown", %{authed: conn} do
    Fake.fail(:projects, %Error{status: 500, code: "internal", message: "GitHub did not answer"})
    {:ok, view, _html} = live(conn, ~p"/projects")
    render_async(view)
    assert has_element?(view, "#projects-error", "GitHub did not answer")
  end

  test "no projects", %{authed: conn} do
    Fake.put(:projects, [])
    {:ok, view, _html} = live(conn, ~p"/projects")
    render_async(view)
    assert has_element?(view, "#projects-empty")
  end
end
