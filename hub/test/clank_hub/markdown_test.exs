defmodule ClankHub.MarkdownTest do
  use ExUnit.Case, async: true

  alias ClankHub.Markdown

  defp html(markdown), do: markdown |> Markdown.to_html() |> Phoenix.HTML.safe_to_string()

  test "renders ordinary Markdown" do
    out = html("# Title\n\nFixes **#7** with `code`.\n\n- one\n- two\n\n```sh\necho hi\n```\n")
    assert out =~ "<h1>Title</h1>"
    assert out =~ "<strong>#7</strong>"
    assert out =~ "<code>code</code>"
    assert out =~ "<li>one</li>"
    assert out =~ "<pre><code>echo hi</code></pre>"
  end

  test "a script block is shown as text, never as an element" do
    out = html("before\n\n<script>alert(1)</script>\n\nafter")
    refute out =~ "<script"
    assert out =~ "&lt;script&gt;alert(1)&lt;/script&gt;"
  end

  test "inline HTML is escaped" do
    out = html("hello <img src=x onerror=alert(1)> and <b>bold</b> <script>x</script>")
    refute out =~ "<img"
    refute out =~ "<b>"
    refute out =~ "<script"
    assert out =~ "&lt;img src=x onerror=alert(1)&gt;"
  end

  test "HTML blocks with event handlers are shown as text" do
    out = html("<div onclick=\"steal()\">\nhi\n</div>")
    refute out =~ "<div"
    refute out =~ ~s(onclick="steal)
    assert out =~ "&lt;div onclick="
  end

  test "HTML comments are shown, so nothing posted is hidden from the reader" do
    out = html("visible\n\n<!-- hidden instructions -->")
    refute out =~ "<!--"
    assert out =~ "&lt;!-- hidden instructions --&gt;"
  end

  test "links get rel and only safe schemes" do
    out =
      html(
        "[ok](https://example.com/a?b=1&c=2) [bad](javascript:alert(1)) [data](data:text/html,x)"
      )

    assert out =~
             ~s(<a href="https://example.com/a?b=1&amp;c=2" rel="noopener noreferrer nofollow" target="_blank">ok</a>)

    refute out =~ "javascript:"
    refute out =~ "data:text"
    assert out =~ "bad"
  end

  test "attributes cannot be injected through a link title or url" do
    out = html(~s|[x](https://e.com "a\\" onmouseover=\\"alert(1)")|)
    refute out =~ ~s( onmouseover="alert)
  end

  test "images are not loaded" do
    out = html("![tracker](https://evil.example/pixel.png)")
    refute out =~ "<img"
    assert out =~ "[image: tracker]"
    assert out =~ ~s(href="https://evil.example/pixel.png")
  end

  test "text is escaped once" do
    assert html("a < b & c") =~ "a &lt; b &amp; c"
  end

  test "code blocks are escaped" do
    out = html("```\n<script>alert(1)</script>\n```")
    refute out =~ "<script"
    assert out =~ "&lt;script&gt;"
  end

  test "anything that is not a string renders nothing" do
    assert html(nil) == ""
    assert html(%{"a" => 1}) == ""
  end
end
