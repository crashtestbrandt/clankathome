defmodule ClankHub.Markdown do
  @moduledoc """
  Renders untrusted Markdown to safe HTML.

  The text comes from an AI agent that has been reading strangers' issues, so
  nothing in it is trusted. The Markdown is parsed to a tree and HTML is built
  from an allow-list:

    * only the tags in `@tags` are emitted, and none of their attributes
      except a link's `href` and `title`
    * every piece of text is escaped
    * raw HTML in the source (blocks, inline tags, comments) is shown as the
      text it is, so the reader sees what would be posted
    * links keep `http`, `https` and `mailto` targets only, and carry
      `rel="noopener noreferrer nofollow"`
    * images are not loaded; they are shown as a link to the image
  """

  @tags ~w(p h1 h2 h3 h4 h5 h6 ul ol li blockquote pre code em strong del
           table thead tbody tr th td br hr)
  @void ~w(br hr)
  @rel "noopener noreferrer nofollow"

  @doc "Returns `{:safe, iodata}` ready for a template."
  @spec to_html(term()) :: Phoenix.HTML.safe()
  def to_html(markdown) when is_binary(markdown) do
    ast =
      case EarmarkParser.as_ast(markdown, gfm_tables: true, breaks: false) do
        {:ok, ast, _messages} -> ast
        {:error, ast, _messages} -> ast
      end

    {:safe, nodes(ast)}
  rescue
    # A parser crash must not take the page down or bypass escaping.
    _ -> {:safe, ["<pre>", escape(markdown), "</pre>"]}
  end

  def to_html(_other), do: {:safe, []}

  defp nodes(list) when is_list(list), do: Enum.map(list, &render/1)

  defp render(text) when is_binary(text), do: escape(text)

  # Raw HTML blocks and comments: show the source, do not interpret it.
  defp render({:comment, _attrs, children, _meta}),
    do: ["<pre class=\"md-raw\">", escape("<!--" <> flatten(children) <> "-->"), "</pre>"]

  defp render({tag, attrs, children, %{verbatim: true}}),
    do: ["<pre class=\"md-raw\">", escape(source(tag, attrs, children)), "</pre>"]

  defp render({"a", attrs, children, _meta}) do
    case safe_url(attr(attrs, "href")) do
      nil ->
        nodes(children)

      href ->
        title = attr(attrs, "title")

        [
          "<a href=\"",
          escape(href),
          "\"",
          if(title, do: [" title=\"", escape(title), "\""], else: []),
          " rel=\"",
          @rel,
          "\" target=\"_blank\">",
          nodes(children),
          "</a>"
        ]
    end
  end

  defp render({"img", attrs, _children, _meta}) do
    alt = attr(attrs, "alt") || ""
    label = escape("[image: " <> alt <> "]")

    case safe_url(attr(attrs, "src")) do
      nil ->
        label

      src ->
        ["<a href=\"", escape(src), "\" rel=\"", @rel, "\" target=\"_blank\">", label, "</a>"]
    end
  end

  defp render({tag, _attrs, _children, _meta}) when tag in @void, do: ["<", tag, ">"]

  defp render({tag, _attrs, children, _meta}) when tag in @tags,
    do: ["<", tag, ">", nodes(children), "</", tag, ">"]

  # Anything else the parser produced: keep its text, drop the element.
  defp render({_tag, _attrs, children, _meta}), do: nodes(children)
  defp render(_other), do: []

  defp attr(attrs, name) do
    case List.keyfind(attrs, name, 0) do
      {^name, value} when is_binary(value) -> value
      _ -> nil
    end
  end

  defp safe_url(nil), do: nil

  defp safe_url(url) do
    trimmed = String.trim(url)

    case URI.new(trimmed) do
      {:ok, %URI{scheme: scheme}} when scheme in ["http", "https", "mailto"] -> trimmed
      _ -> nil
    end
  end

  defp source(tag, attrs, children) do
    attributes = Enum.map_join(attrs, fn {k, v} -> " #{k}=\"#{v}\"" end)
    "<#{tag}#{attributes}>" <> flatten(children) <> "</#{tag}>"
  end

  defp flatten(children) when is_list(children), do: Enum.map_join(children, "\n", &flatten/1)
  defp flatten(text) when is_binary(text), do: text

  defp flatten({tag, attrs, children, _meta}) when is_binary(tag),
    do: source(tag, attrs, children)

  defp flatten(_other), do: ""

  defp escape(text), do: text |> Phoenix.HTML.html_escape() |> Phoenix.HTML.safe_to_string()
end
