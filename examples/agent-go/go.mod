module github.com/fossai-os/UFS/examples/agent-go

go 1.26.0

require (
	github.com/fossai-os/UFS/sdk/go v0.0.0
	golang.org/x/sys v0.51.0
	golang.org/x/term v0.49.0
)

require github.com/ebitengine/purego v0.11.3 // indirect

replace github.com/fossai-os/UFS/sdk/go => ../../sdk/go
