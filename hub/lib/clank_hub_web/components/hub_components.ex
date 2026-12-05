defmodule ClankHubWeb.HubComponents do
  @moduledoc """
  Components specific to clank: work-kind and state tags, meters, relative
  times, panels and empty states. Styles live in `assets/css/app.css` and are
  documented in `STYLE.md`.
  """
  use Phoenix.Component

  alias ClankHubWeb.Format

  @doc "A work-kind tag: fix, triage or review. Other kinds get a plain tag."
  attr :kind, :any, required: true

  def kind_tag(assigns) do
    ~H"""
    <span class={["tag", @kind in ~w(fix triage review) && "tag-#{@kind}"]}>{to_string(@kind)}</span>
    """
  end

  @doc "A tag with a semantic tone."
  attr :tone, :atom, default: :neutral
  attr :rest, :global
  slot :inner_block, required: true

  def tag(assigns) do
    ~H"""
    <span class={["tag", @tone != :neutral && "tag-#{@tone}"]} {@rest}>
      {render_slot(@inner_block)}
    </span>
    """
  end

  @doc "A relative time with the UTC time as its tooltip."
  attr :at, :any, required: true
  attr :now, :any, required: true
  attr :class, :any, default: nil

  def time(assigns) do
    ~H"""
    <time datetime={is_binary(@at) && @at} title={Format.absolute(@at)} class={["tabular", @class]}>
      {Format.relative(@at, @now)}
    </time>
    """
  end

  @doc """
  A thin horizontal meter. `value` and `pace` are fractions from 0 to 1.
  `pace`, when given, draws the vertical marker.
  """
  attr :value, :any, required: true
  attr :pace, :any, default: nil
  attr :tone, :atom, default: :neutral
  attr :label, :string, required: true

  def meter(assigns) do
    ~H"""
    <div
      class={["meter", @tone != :neutral && "meter-#{@tone}"]}
      role="meter"
      aria-label={@label}
      aria-valuemin="0"
      aria-valuemax="100"
      aria-valuenow={Format.width(@value)}
    >
      <div class="meter-fill" style={"width: #{Format.width(@value)}%"}></div>
      <div
        :if={is_number(@pace)}
        class="meter-pace"
        style={"left: #{Format.width(@pace)}%"}
        title={"#{Format.percent(@pace)} of the window has elapsed"}
      >
      </div>
    </div>
    """
  end

  @doc "A bordered card with an optional heading row."
  attr :id, :string, default: nil
  attr :title, :string, default: nil
  attr :class, :any, default: nil
  attr :body_class, :any, default: "panel-body"
  slot :actions
  slot :inner_block, required: true

  def panel(assigns) do
    ~H"""
    <section id={@id} class={["panel", @class]}>
      <div :if={@title} class="panel-head">
        <h2 class="section-label">{@title}</h2>
        <div :if={@actions != []} class="flex items-center gap-2">{render_slot(@actions)}</div>
      </div>
      <div class={@body_class}>{render_slot(@inner_block)}</div>
    </section>
    """
  end

  @doc "The quiet message shown where a list would be."
  attr :id, :string, default: nil
  slot :inner_block, required: true

  def empty(assigns) do
    ~H"""
    <p id={@id} class="muted py-6 text-center">{render_slot(@inner_block)}</p>
    """
  end

  @doc "An inline message from the daemon: a 409, a 422, or a failed load."
  attr :id, :string, default: nil
  attr :tone, :atom, default: :error
  slot :inner_block, required: true

  def notice(assigns) do
    ~H"""
    <div
      id={@id}
      role="alert"
      class={[
        "rounded-field border px-3 py-2",
        @tone == :error && "border-error/50 bg-error/10",
        @tone == :warning && "border-warning/50 bg-warning/10",
        @tone == :success && "border-success/50 bg-success/10",
        @tone == :info && "border-info/50 bg-info/10"
      ]}
    >
      {render_slot(@inner_block)}
    </div>
    """
  end
end
