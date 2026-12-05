defmodule ClankHub.Daemon.Error do
  @moduledoc """
  An error from the daemon. `status` and `code` follow the contract's error
  table; `message` is written for a person. Transport failures other than
  "nothing is listening" use status `nil` and code `"transport"`.
  """

  @enforce_keys [:code, :message]
  defstruct [:status, :code, :message]

  @type t :: %__MODULE__{status: pos_integer() | nil, code: String.t(), message: String.t()}

  @doc "Builds an error from an HTTP status and a decoded (or undecodable) body."
  @spec from_response(pos_integer(), term()) :: t()
  def from_response(status, %{"error" => %{} = error}) do
    %__MODULE__{
      status: status,
      code: string(error["code"]) || default_code(status),
      message: string(error["message"]) || "The daemon answered #{status}."
    }
  end

  def from_response(status, _body) do
    %__MODULE__{
      status: status,
      code: default_code(status),
      message: "The daemon answered #{status}."
    }
  end

  defp string(value) when is_binary(value) and value != "", do: value
  defp string(_), do: nil

  defp default_code(400), do: "bad_request"
  defp default_code(401), do: "unauthorized"
  defp default_code(403), do: "forbidden_host"
  defp default_code(404), do: "not_found"
  defp default_code(409), do: "conflict"
  defp default_code(422), do: "invalid"
  defp default_code(_), do: "internal"
end
