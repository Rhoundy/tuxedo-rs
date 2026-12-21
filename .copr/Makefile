# Builds the source RPM on COPR (the "make_srpm" source method).
# COPR runs `make -f .copr/Makefile srpm outdir=<dir>` as root in a
# throwaway Fedora chroot with network access.
#
# The checkout may belong to another user than root, so git is told to
# trust it for this build only, without changing any git config file.
topdir := $(abspath $(dir $(lastword $(MAKEFILE_LIST)))/..)

srpm:
	dnf -y install cargo git-core rpm-build tar xz
	cd $(topdir) && GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=safe.directory \
		GIT_CONFIG_VALUE_0=$(topdir) packaging/fedora/make-srpm.sh HEAD $(outdir)

.PHONY: srpm
